use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::embed::embedded_initial_tree;
use crate::minds::find_on_path;
use crate::paths::{is_ignored_worktree_name, resolve_under_root_no_symlinks};
use crate::security::random_hex;
use crate::store::{atomic_write, changed_prefixes, sha256_hex};

/// Exit code emitted by a running kernel when a newly built core is ready to take over.
pub const RELAUNCH_EXIT_CODE: i32 = 75;
/// Default seconds a rebuilt kernel has to report itself alive before the launcher rolls back.
pub const DEFAULT_ALIVE_TIMEOUT_SECS: u64 = 20;
const MAX_COMPILER_DIAG_BYTES: usize = 8 * 1024;
const RUST_TOOLCHAIN_VERSION: &str = "1.92.0";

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
            };
        }
    }
    CoreState::default()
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

pub fn builtin_core_hash() -> Option<String> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let embedded = embedded_initial_tree().ok()?;
            let mut tree = BTreeMap::new();
            for (path, bytes) in embedded {
                if path.starts_with("core/") {
                    tree.insert(path, sha256_hex(&bytes));
                }
            }
            Some(core_tree_hash(&tree))
        })
        .clone()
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
    let mut cur = load_core_state(data_dir);
    if let Some(hash) = core_hash
        && !hash.is_empty()
    {
        cur.by_core_hash
            .insert(hash.to_string(), core_id.to_string());
    }
    let next = CoreState {
        active: Some(core_id.to_string()),
        previous: cur.active,
        failures: 0,
        unproven: true,
        by_core_hash: cur.by_core_hash,
    };
    save_core_state(data_dir, &next)?;
    Ok(next)
}

/// Switches `cores/current` to match `target_tree`'s `core/` content hash when returning to
/// another life (either built-in or a previously built core for that version).
/// Returns `Ok(true)` if the active core changed and a relaunch is required.
pub fn sync_core_for_life(
    data_dir: &Path,
    target_tree: &BTreeMap<String, String>,
) -> Result<bool, String> {
    let mut cur = load_core_state(data_dir);
    let target_hash = core_tree_hash(target_tree);
    let desired: Option<Option<String>> =
        if builtin_core_hash().as_deref() == Some(target_hash.as_str()) {
            Some(None)
        } else if let Some(core_id) = cur.by_core_hash.get(&target_hash).cloned()
            && core_binary_path(data_dir, &core_id).is_file()
        {
            Some(Some(core_id))
        } else {
            None
        };

    let Some(desired_active) = desired else {
        return Ok(false);
    };
    if desired_active == cur.active {
        return Ok(false);
    }

    cur.previous = cur.active.take();
    cur.active = desired_active.clone();
    cur.failures = 0;
    cur.unproven = desired_active.is_some();
    save_core_state(data_dir, &cur)?;
    Ok(true)
}

pub fn revert_to_builtin_core(data_dir: &Path) -> Result<CoreState, String> {
    let cur = load_core_state(data_dir);
    let next = CoreState {
        active: None,
        previous: None,
        failures: 0,
        unproven: false,
        by_core_hash: cur.by_core_hash,
    };
    save_core_state(data_dir, &next)?;
    Ok(next)
}

/// Signals to the launcher (if we were launched as a child) that servers are bound and alive.
pub fn signal_core_ready() {
    if let Ok(path) = std::env::var("EVOLUTIO_READY_FILE")
        && !path.trim().is_empty()
    {
        let _ = atomic_write(Path::new(&path), b"alive\n");
    }
}

pub fn alive_timeout() -> Duration {
    let secs = std::env::var("EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or(DEFAULT_ALIVE_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

/// Self-launching supervisor.
///
/// - When already running as a launched child (`EVOLUTIO_CORE_CHILD=1`), starts a parent-death
///   guard so the child never outlives its launcher, and returns `None` to run this kernel.
/// - When `cores/current` is `builtin` (no rebuilt core active), returns `None` so the built-in
///   kernel runs directly in-process with zero extra child process.
/// - When `cores/current` names a rebuilt core, supervises it with the 20-second alive check,
///   automatic crash/hang/two-failure fallback to the previous working core, and relaunch on exit 75.
pub fn run_launcher_if_needed(data_dir: &Path, raw_args: &[String]) -> Option<i32> {
    if std::env::var_os("EVOLUTIO_CORE_CHILD").is_some() {
        spawn_parent_death_guard();
        return None;
    }

    let initial = load_core_state(data_dir);
    initial.active.as_ref()?;

    run_launcher_loop(data_dir, raw_args)
}

/// Runs the supervisor loop after a rebuilt core is active (either at startup or after an
/// in-process kernel requests relaunch via `relaunch_requested`).
/// Returns `None` if fallback reverted all the way back to the built-in kernel so the caller
/// can run the built-in kernel directly in-process.
pub fn run_launcher_loop(data_dir: &Path, raw_args: &[String]) -> Option<i32> {
    let timeout = alive_timeout();
    let cores = cores_dir(data_dir);
    let _ = fs::create_dir_all(&cores);

    loop {
        let mut state = load_core_state(data_dir);
        let Some(active_id) = state.active.clone() else {
            // Reverted to built-in core: run in-process!
            return None;
        };

        let bin_path = core_binary_path(data_dir, &active_id);
        if state.failures >= 2 || !bin_path.is_file() {
            let bad = state.active.take();
            state.active = state.previous.take();
            state.failures = 0;
            state.unproven = false;
            let _ = save_core_state(data_dir, &state);
            tracing::warn!(
                bad_core = bad.as_deref().unwrap_or(""),
                fallback = state.active.as_deref().unwrap_or("builtin"),
                "Skipping failing rebuilt core and falling back to previous working core"
            );
            continue;
        }

        let ready_file = cores.join(format!(".ready-{}", random_hex(6)));
        let _ = fs::remove_file(&ready_file);

        let mut cmd = Command::new(&bin_path);
        cmd.args(raw_args)
            .env("EVOLUTIO_CORE_CHILD", "1")
            .env("EVOLUTIO_LAUNCHER_PID", std::process::id().to_string())
            .env("EVOLUTIO_READY_FILE", &ready_file)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Could not start rebuilt core {active_id}: {e}; reverting.");
                revert_failed_core(data_dir, &mut state, true);
                continue;
            }
        };

        // Wait up to `timeout` (default 20s) for the child to write its ready file.
        let deadline = Instant::now() + timeout;
        let mut became_ready = false;
        let mut early_exit: Option<i32> = None;

        loop {
            if ready_file.is_file() {
                became_ready = true;
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    early_exit = Some(status.code().unwrap_or(1));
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

        let _ = fs::remove_file(&ready_file);

        if became_ready {
            if state.unproven || state.failures > 0 {
                state.unproven = false;
                state.failures = 0;
                let _ = save_core_state(data_dir, &state);
            }
            let exit_code = child.wait().ok().and_then(|s| s.code()).unwrap_or(0);
            if exit_code == RELAUNCH_EXIT_CODE {
                tracing::info!("Relaunching into updated core...");
                continue;
            }
            return Some(exit_code);
        }

        // Either crashed early or hung past the alive timeout!
        if early_exit.is_none() {
            let _ = child.kill();
            let _ = child.wait();
            tracing::warn!(
                "Rebuilt core {active_id} did not become alive within {}s; replacing with previous working core.",
                timeout.as_secs()
            );
            eprintln!(
                "Evolutio: rebuilt core did not respond within {} seconds; switching back to the previous core.",
                timeout.as_secs()
            );
            revert_failed_core(data_dir, &mut state, true);
            continue;
        }

        let code = early_exit.unwrap_or(1);
        let force_revert = state.unproven || state.failures + 1 >= 2;
        tracing::warn!(
            "Rebuilt core {active_id} exited early (code {code}); force_revert={force_revert}"
        );
        eprintln!(
            "Evolutio: rebuilt core stopped during startup; switching back to the previous core."
        );
        revert_failed_core(data_dir, &mut state, force_revert);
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
                        std::process::exit(0);
                    }
                }
            });
    }
}

fn revert_failed_core(data_dir: &Path, state: &mut CoreState, revert_immediately: bool) {
    if revert_immediately {
        state.active = state.previous.take();
        state.failures = 0;
        state.unproven = false;
    } else {
        state.failures = state.failures.saturating_add(1);
    }
    let _ = save_core_state(data_dir, state);
}

/// Classifies changes under `core/` between `parent_tree` and `candidate_tree`.
pub fn classify_core_changes(
    parent_tree: &BTreeMap<String, String>,
    candidate_tree: &BTreeMap<String, String>,
) -> Option<(CoreBuildKind, Vec<String>)> {
    let mut core_files: Vec<String> = changed_prefixes(parent_tree, candidate_tree)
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
    let n = files.len();
    let noun = if n == 1 { "file" } else { "files" };
    match kind {
        CoreBuildKind::Engine => format!(
            "The mind wants to rebuild the simulation engine ({n} {noun} changed). The game will keep running without restarting."
        ),
        CoreBuildKind::Kernel => format!(
            "The mind wants to rebuild Evolutio's own core ({n} {noun} changed). If it passes its self-test, Evolutio will switch to it and fall back automatically if it does not start cleanly within 20 seconds."
        ),
    }
}

/// Finds a Rust toolchain: private `<data>/toolchain` first, then system `cargo`.
pub fn detect_toolchain(data_dir: &Path) -> ToolchainInfo {
    let private_root = data_dir.join("toolchain");
    let cargo_name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let private_cargo = private_root.join("cargo").join("bin").join(cargo_name);

    let (cargo_path, source, rustup_home, cargo_home) = if private_cargo.is_file() {
        (
            Some(private_cargo),
            "private".to_string(),
            Some(private_root.join("rustup")),
            Some(private_root.join("cargo")),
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

fn check_wasm_target_installed(
    cargo_path: &Path,
    rustup_home: Option<&Path>,
    cargo_home: Option<&Path>,
) -> bool {
    let rustc_name = if cfg!(windows) { "rustc.exe" } else { "rustc" };
    let rustc = cargo_path
        .parent()
        .map(|d| d.join(rustc_name))
        .filter(|p| p.is_file())
        .or_else(|| find_on_path("rustc"))
        .unwrap_or_else(|| PathBuf::from(rustc_name));

    let mut cmd = Command::new(&rustc);
    cmd.args(["--print", "sysroot"]);
    if let Some(rh) = rustup_home {
        cmd.env("RUSTUP_HOME", rh);
    }
    if let Some(ch) = cargo_home {
        cmd.env("CARGO_HOME", ch);
    }
    let Ok(out) = cmd.output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let sysroot = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    sysroot
        .join("lib")
        .join("rustlib")
        .join("wasm32-unknown-unknown")
        .is_dir()
}

/// Privately downloads `rustup-init` and installs Rust + `wasm32-unknown-unknown` solely
/// inside `<data>/toolchain/`, without modifying the user's shell or global PATH.
pub async fn install_private_toolchain(
    client: &reqwest::Client,
    data_dir: &Path,
    cancel: CancellationToken,
) -> Result<ToolchainInfo, String> {
    let triple = host_rustup_triple().ok_or_else(|| {
        "Automatic toolchain download is not available for this system.".to_string()
    })?;
    let bin_name = if cfg!(windows) {
        "rustup-init.exe"
    } else {
        "rustup-init"
    };
    let url = format!("https://static.rust-lang.org/rustup/dist/{triple}/{bin_name}");
    let private_root = data_dir.join("toolchain");
    let rustup_home = private_root.join("rustup");
    let cargo_home = private_root.join("cargo");
    fs::create_dir_all(&private_root).map_err(|e| format!("create toolchain folder: {e}"))?;

    let init_path = private_root.join(bin_name);
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        r = client.get(&url).timeout(Duration::from_secs(120)).send() => {
            r.map_err(|_| "Could not download the Rust toolchain installer. Check your internet connection.".to_string())?
        }
    };
    if !resp.status().is_success() {
        return Err(format!(
            "Could not download the Rust toolchain installer (status {}).",
            resp.status().as_u16()
        ));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|_| "Download of the Rust toolchain installer was interrupted.".to_string())?;
    atomic_write(&init_path, &bytes)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&init_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod rustup-init: {e}"))?;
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
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    let output = tokio::select! {
        _ = cancel.cancelled() => return Err("Stopped.".to_string()),
        out = cmd.output() => out.map_err(|e| format!("Could not run rustup-init: {e}"))?,
    };
    let _ = fs::remove_file(&init_path);
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Private Rust toolchain install failed: {}",
            trim_compiler_errors(&stderr, 1024)
        ));
    }
    Ok(detect_toolchain(data_dir))
}

fn host_rustup_triple() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Some("aarch64-unknown-linux-gnu"),
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("windows", "x86_64") => Some("x86_64-pc-windows-msvc"),
        ("windows", "aarch64") => Some("aarch64-pc-windows-msvc"),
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
    let tc = detect_toolchain(data_dir);
    if !tc.available {
        return Err(
            "No Rust compiler was found on this computer. Open Keeper -> Core to install a private toolchain."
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

    let staging = cores_dir(data_dir).join(format!("build-{}", random_hex(5)));
    let content_hash = prepare_workspace_staging(candidate_dir, &staging)?;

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

async fn run_cargo(
    staging: &Path,
    target_dir: &Path,
    data_dir: &Path,
    content_hash: &str,
    tc: &ToolchainInfo,
    args: &[&str],
    cancel: &CancellationToken,
) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(&tc.cargo_path);
    cmd.current_dir(staging)
        .args(args)
        .env("CARGO_TARGET_DIR", target_dir)
        .env("EVOLUTIO_BUILD_CONTENT_HASH", content_hash)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if tc.source == "private" {
        let root = data_dir.join("toolchain");
        cmd.env("RUSTUP_HOME", root.join("rustup"));
        cmd.env("CARGO_HOME", root.join("cargo"));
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

/// Writes the candidate's `core/` and `genome/` files into a clean Cargo workspace staging folder
/// with fresh file timestamps (`fs::write`) and returns a deterministic content SHA-256 hash.
fn prepare_workspace_staging(candidate_dir: &Path, staging: &Path) -> Result<String, String> {
    let _ = fs::remove_dir_all(staging);
    fs::create_dir_all(staging.join("genome"))
        .map_err(|e| format!("create staging genome: {e}"))?;
    fs::create_dir_all(staging.join("core")).map_err(|e| format!("create staging core: {e}"))?;

    let mut staged_hashes: BTreeMap<String, String> = BTreeMap::new();
    copy_tree_filtered(candidate_dir, candidate_dir, staging, &mut staged_hashes)?;

    let core_cargo = candidate_dir.join("core/Cargo.toml");
    if !core_cargo.is_file() {
        return Err("Candidate is missing core/Cargo.toml.".to_string());
    }
    let cargo_bytes = fs::read(&core_cargo).map_err(|e| format!("read core/Cargo.toml: {e}"))?;
    fs::write(staging.join("Cargo.toml"), &cargo_bytes)
        .map_err(|e| format!("stage workspace Cargo.toml: {e}"))?;
    staged_hashes.insert("Cargo.toml".to_string(), sha256_hex(&cargo_bytes));

    let core_lock = candidate_dir.join("core/Cargo.lock");
    if core_lock.is_file()
        && let Ok(lock_bytes) = fs::read(&core_lock)
    {
        let _ = fs::write(staging.join("Cargo.lock"), &lock_bytes);
        staged_hashes.insert("Cargo.lock".to_string(), sha256_hex(&lock_bytes));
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

fn copy_tree_filtered(
    root: &Path,
    dir: &Path,
    staging: &Path,
    staged_hashes: &mut BTreeMap<String, String>,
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
            copy_tree_filtered(root, &path, staging, staged_hashes)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if rel == "core/Cargo.toml" || rel == "core/Cargo.lock" {
                continue;
            }
            let dest = if rel.starts_with("core/") {
                resolve_under_root_no_symlinks(staging, &rel).map_err(|e| e.to_string())?
            } else {
                resolve_under_root_no_symlinks(&staging.join("genome"), &rel)
                    .map_err(|e| e.to_string())?
            };
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
            }
            let bytes = fs::read(&path).map_err(|e| format!("read {rel}: {e}"))?;
            // Write fresh bytes (never preserve stale mtime) so cargo sees current content.
            fs::write(&dest, &bytes).map_err(|e| format!("write {rel}: {e}"))?;
            staged_hashes.insert(rel, sha256_hex(&bytes));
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
