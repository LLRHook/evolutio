pub mod core_rebuild;
pub mod csp_stream;
pub mod embed;
pub mod keeper;
pub mod minds;
pub mod paths;
pub mod play_server;
pub mod protocol;
pub mod proxy;
pub mod secrets;
pub mod security;
pub mod seeds;
pub mod store;
pub mod vendor;
pub mod watch;
pub mod watcher;
pub mod window;
pub mod wish;

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::core_rebuild::PendingCoreBuild;
use crate::minds::{StreamLimits, build_mind_http_client};
use crate::secrets::SecretStore;
use crate::security::{OriginGuard, OriginKind};
use crate::store::{MindConfig, Store, now_epoch_ms};
use crate::vendor::{DEFAULT_JSDELIVR_BASE, DEFAULT_VENDOR_TIMEOUT};
use crate::wish::{
    ActiveWishInfo, BirthDecision, PendingSaveRequest, ProbeReport, QueuedWish, WishCommand,
    arm_frame_watchdog, resume_held_birth_on_boot,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    Window,
    Serve,
}

#[derive(Debug, Clone, Serialize)]
pub struct SseEvent {
    pub event: String,
    pub data: serde_json::Value,
}

pub trait WindowController: Send + Sync {
    fn open_keeper_url(&self, url: String) -> bool;
    fn open_play_url(&self, url: String) -> bool;
    fn recreate_play_url(&self, url: String) -> bool;
    fn open_external_url(&self, url: String) -> bool;
    fn exit_for_relaunch(&self) -> bool {
        false
    }
    /// Verifies that the native window's own event loop is actively answering events.
    /// Used together with page heartbeats to decide when a rebuilt core is `healthy`.
    fn ping_window_loop(&self) -> bool {
        true
    }
}

pub struct ServeWindowController;

impl WindowController for ServeWindowController {
    fn open_keeper_url(&self, _url: String) -> bool {
        false
    }
    fn open_play_url(&self, _url: String) -> bool {
        false
    }
    fn recreate_play_url(&self, _url: String) -> bool {
        false
    }
    fn open_external_url(&self, url: String) -> bool {
        let _ = open::that(url);
        true
    }
}

#[derive(Default)]
pub struct FrameHealth {
    pub last_alive_ms: u64,
    pub last_alive_life: Option<String>,
    pub watchdog_life: Option<String>,
    pub watchdog_birth_ms: u64,
    pub watchdog_cancel: Option<CancellationToken>,
}

#[derive(Default)]
pub struct RateTracker {
    pub mind_call_timestamps: VecDeque<Instant>,
    pub ask_timestamps: VecDeque<Instant>,
}

impl RateTracker {
    fn prune(queue: &mut VecDeque<Instant>) {
        let hour = Duration::from_secs(3600);
        while let Some(&front) = queue.front() {
            if front.elapsed() >= hour {
                queue.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn has_mind_call_budget(&mut self, max_per_hour: u32) -> bool {
        Self::prune(&mut self.mind_call_timestamps);
        self.mind_call_timestamps.len() < max_per_hour as usize
    }

    pub fn try_consume_mind_call(&mut self, max_per_hour: u32) -> bool {
        Self::prune(&mut self.mind_call_timestamps);
        if self.mind_call_timestamps.len() >= max_per_hour as usize {
            return false;
        }
        self.mind_call_timestamps.push_back(Instant::now());
        true
    }

    pub fn try_consume_ask(
        &mut self,
        max_ask_per_hour: u32,
        max_mind_per_hour: u32,
    ) -> Result<(), &'static str> {
        Self::prune(&mut self.ask_timestamps);
        Self::prune(&mut self.mind_call_timestamps);
        if self.ask_timestamps.len() >= max_ask_per_hour as usize {
            return Err("ask");
        }
        if self.mind_call_timestamps.len() >= max_mind_per_hour as usize {
            return Err("mind");
        }
        let now = Instant::now();
        self.ask_timestamps.push_back(now);
        self.mind_call_timestamps.push_back(now);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FailedAttempt {
    pub wish_text: String,
    pub parent_life: String,
    pub tree: std::collections::BTreeMap<String, String>,
    pub messages: Vec<crate::minds::ChatMessage>,
    pub failure_reason: String,
}

#[derive(Default)]
pub struct WishCoordinator {
    pub active: Option<ActiveWishInfo>,
    pub queue: VecDeque<QueuedWish>,
    pub cancel: Option<CancellationToken>,
    pub ask_waiter: Option<(String, oneshot::Sender<String>)>,
    pub choose_waiter: Option<(String, Vec<String>, oneshot::Sender<String>)>,
    pub probe_waiters: HashMap<String, mpsc::UnboundedSender<ProbeReport>>,
    pub save_waiter: Option<PendingSaveRequest>,
    pub birth_decision_waiter: Option<oneshot::Sender<BirthDecision>>,
    pub last_failed_attempt: Option<FailedAttempt>,
}

pub struct AppState {
    pub store: Mutex<Store>,
    pub secrets: SecretStore,
    pub http_client: reqwest::Client,
    pub vendor_mirror: String,
    pub vendor_timeout: Duration,
    pub mind_limits: StreamLimits,
    pub play_guard: Arc<OriginGuard>,
    pub keeper_guard: Arc<OriginGuard>,
    pub mode: RunMode,
    pub window_control: Arc<dyn WindowController>,
    pub events_tx: broadcast::Sender<SseEvent>,
    pub sse_clients: AtomicUsize,
    pub frame_generation: AtomicU64,
    pub save_epoch: AtomicU64,
    pub save_epoch_loaded: AtomicU64,
    pub trial_waiting_hidden: AtomicBool,
    /// The native window shows Keeper, not the game. Without this a crashed game page looks the same.
    pub keeper_shown: AtomicBool,
    pub frame_health: Mutex<FrameHealth>,
    pub last_save_error: Mutex<Option<String>>,
    pub rate_limits: Mutex<RateTracker>,
    pub wish_coord: tokio::sync::Mutex<WishCoordinator>,
    pub pending_core_build: tokio::sync::Mutex<Option<PendingCoreBuild>>,
    pub core_build_gate: tokio::sync::Mutex<()>,
    pub core_build_waiting: AtomicUsize,
    pub trial_mutex: tokio::sync::Mutex<()>,
    pub wish_tx: mpsc::UnboundedSender<WishCommand>,
    pub trial_timeout: Duration,
    pub watchdog_timeout: Duration,
    pub birth_save_timeout: Duration,
    pub thinking_pulse_interval: Duration,
    pub relaunch_requested: AtomicBool,
    pub shutdown: CancellationToken,
}

impl AppState {
    /// Returns true if a trial or litter candidate iframe is currently live in the browser.
    pub async fn is_candidate_active(&self) -> bool {
        if self.trial_mutex.try_lock().is_err() {
            return true;
        }
        let coord = self.wish_coord.lock().await;
        coord.active.as_ref().is_some_and(|w| w.phase == "choosing")
    }
    pub fn set_save_error(&self, err: Option<String>) {
        let changed = {
            let mut slot = self.last_save_error.lock().unwrap();
            if *slot != err {
                *slot = err.clone();
                true
            } else {
                false
            }
        };
        if changed {
            self.emit("status", serde_json::json!({ "saveError": err }));
        }
    }

    pub fn last_save_error(&self) -> Option<String> {
        self.last_save_error.lock().unwrap().clone()
    }

    pub fn emit(&self, event: &str, data: serde_json::Value) {
        let _ = self.events_tx.send(SseEvent {
            event: event.to_string(),
            data,
        });
    }

    pub fn set_trial_waiting_hidden(&self, waiting: bool) {
        self.trial_waiting_hidden.store(waiting, Ordering::Relaxed);
    }

    pub fn bump_frame_generation(&self) -> u64 {
        self.frame_generation.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn frame_generation(&self) -> u64 {
        self.frame_generation.load(Ordering::Relaxed)
    }

    pub fn bump_save_epoch(&self) -> u64 {
        self.save_epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn save_epoch(&self) -> u64 {
        self.save_epoch.load(Ordering::SeqCst)
    }

    pub fn note_save_epoch_loaded(&self, epoch: u64) {
        self.save_epoch_loaded.fetch_max(epoch, Ordering::SeqCst);
    }

    pub fn is_frame_connected(&self) -> bool {
        let health = self.frame_health.lock().unwrap();
        let now = now_epoch_ms();
        let recent_alive =
            health.last_alive_ms > 0 && now.saturating_sub(health.last_alive_ms) < 20_000;
        recent_alive || self.sse_clients.load(Ordering::Relaxed) > 0
    }

    pub fn record_frame_alive(&self, reported_life: Option<&str>) {
        let now = now_epoch_ms();
        let mut disarmed = false;
        {
            let mut health = self.frame_health.lock().unwrap();
            health.last_alive_ms = now;
            if let Some(l) = reported_life {
                health.last_alive_life = Some(l.to_string());
            }

            if let Some(expected_life) = health.watchdog_life.clone() {
                let ok = match reported_life {
                    Some(l) if !l.is_empty() => l == expected_life,
                    _ => now >= health.watchdog_birth_ms.saturating_add(500),
                };
                if ok {
                    if let Some(cancel) = health.watchdog_cancel.take() {
                        cancel.cancel();
                    }
                    health.watchdog_life = None;
                    disarmed = true;
                }
            }
        }
        if disarmed {
            let store = self.store.lock().unwrap();
            store.clear_pending_watchdog();
        }
        // In native window mode, only signal core readiness to the launcher once the window's
        // page has actually booted and sent its first heartbeat (Finding 1).
        if self.mode == RunMode::Window {
            crate::core_rebuild::signal_core_ready();
        }
    }

    /// Reads the active mind config and retrieves its key WITHOUT holding the store lock during keychain I/O.
    pub fn active_mind(&self) -> Option<(MindConfig, Option<String>)> {
        let cfg = {
            let store = self.store.lock().unwrap();
            let file = store.load_minds().ok()?;
            let active_id = file.active.as_deref()?;
            file.minds.into_iter().find(|m| m.id == active_id)?
        };
        let key = self.secrets.get_key(&cfg.id, &cfg.base_url);
        Some((cfg, key))
    }

    /// Returns the cookie-free keeper URL with the API token in the URL fragment (`#<token>`).
    pub fn keeper_page_url(&self, page: &str) -> String {
        let safe_page = match page {
            "minds" | "limits" | "recovery" | "seeds" | "core" => page,
            _ => "minds",
        };
        format!(
            "http://localhost:{}/{}#{}",
            self.keeper_guard.port,
            safe_page,
            self.keeper_guard.keeper_api_token()
        )
    }

    pub fn play_auth_url(&self) -> String {
        let token = self.play_guard.mint_token();
        format!(
            "http://127.0.0.1:{}/_auth?token={}&next=/frame/",
            self.play_guard.port, token
        )
    }

    pub fn play_home_url(&self) -> String {
        format!("http://127.0.0.1:{}/frame/", self.play_guard.port)
    }
}

pub struct ServerConfig {
    pub data_dir: PathBuf,
    pub mode: RunMode,
    pub allow_keychain: bool,
    pub fixed_play_port: Option<u16>,
    pub fixed_keeper_port: Option<u16>,
    pub vendor_mirror: Option<String>,
    pub vendor_timeout: Duration,
    pub mind_limits: StreamLimits,
    pub trial_timeout: Duration,
    pub watchdog_timeout: Duration,
    pub enable_watcher: bool,
}

impl ServerConfig {
    pub fn for_cli(data_dir: PathBuf, mode: RunMode) -> Self {
        Self {
            data_dir,
            mode,
            allow_keychain: true,
            fixed_play_port: None,
            fixed_keeper_port: None,
            vendor_mirror: None,
            vendor_timeout: DEFAULT_VENDOR_TIMEOUT,
            mind_limits: StreamLimits::default(),
            trial_timeout: Duration::from_secs(45),
            watchdog_timeout: Duration::from_secs(8),
            enable_watcher: true,
        }
    }
}

pub struct RunningServers {
    pub state: Arc<AppState>,
    pub play_addr: SocketAddr,
    pub keeper_addr: SocketAddr,
    pub play_url: String,
    pub keeper_url: String,
    pub proxy_port: Option<u16>,
    pub shutdown: CancellationToken,
}

pub async fn start_servers(
    cfg: ServerConfig,
    window_control: Arc<dyn WindowController>,
) -> Result<RunningServers, String> {
    let store = Store::open(cfg.data_dir.clone())?;
    let pending_wd = store.load_pending_watchdog();
    let held_birth = store.load_held_birth();

    let play_listener = if let Some(port) = cfg.fixed_play_port {
        TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|e| format!("failed binding play port {port}: {e}"))?
    } else if let Some(remembered) = store.read_remembered_port() {
        match TcpListener::bind(("127.0.0.1", remembered)).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(|e| format!("failed binding play port: {e}"))?,
        }
    } else {
        TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| format!("failed binding play port: {e}"))?
    };

    let play_addr = play_listener
        .local_addr()
        .map_err(|e| format!("play local_addr: {e}"))?;
    let _ = store.write_remembered_port(play_addr.port());

    let keeper_v4 = TcpListener::bind(("127.0.0.1", cfg.fixed_keeper_port.unwrap_or(0)))
        .await
        .map_err(|e| format!("failed binding keeper port: {e}"))?;
    let keeper_addr = keeper_v4
        .local_addr()
        .map_err(|e| format!("keeper local_addr: {e}"))?;
    let mut keeper_listeners = vec![keeper_v4];
    // Best-effort IPv6 loopback bind on the same port so `localhost` works on IPv6-first resolvers too.
    if let Ok(keeper_v6) = TcpListener::bind(SocketAddrV6::new(
        Ipv6Addr::LOCALHOST,
        keeper_addr.port(),
        0,
        0,
    ))
    .await
    {
        keeper_listeners.push(keeper_v6);
    }

    let play_guard = Arc::new(OriginGuard::new(OriginKind::Play, play_addr.port()));
    let keeper_guard = Arc::new(OriginGuard::new(OriginKind::Keeper, keeper_addr.port()));
    let http_client = build_mind_http_client()?;

    let (events_tx, _) = broadcast::channel(256);
    let (wish_tx, wish_rx) = mpsc::unbounded_channel();

    let shutdown = CancellationToken::new();

    let state = Arc::new(AppState {
        store: Mutex::new(store),
        secrets: SecretStore::new(cfg.data_dir, cfg.allow_keychain),
        http_client,
        vendor_mirror: cfg
            .vendor_mirror
            .unwrap_or_else(|| DEFAULT_JSDELIVR_BASE.to_string()),
        vendor_timeout: cfg.vendor_timeout,
        mind_limits: cfg.mind_limits,
        play_guard,
        keeper_guard,
        mode: cfg.mode,
        window_control,
        events_tx,
        sse_clients: AtomicUsize::new(0),
        frame_generation: AtomicU64::new(1),
        save_epoch: AtomicU64::new(1),
        save_epoch_loaded: AtomicU64::new(1),
        trial_waiting_hidden: AtomicBool::new(false),
        keeper_shown: AtomicBool::new(false),
        frame_health: Mutex::new(FrameHealth::default()),
        last_save_error: Mutex::new(None),
        rate_limits: Mutex::new(RateTracker::default()),
        wish_coord: tokio::sync::Mutex::new(WishCoordinator::default()),
        pending_core_build: tokio::sync::Mutex::new(None),
        core_build_gate: tokio::sync::Mutex::new(()),
        core_build_waiting: AtomicUsize::new(0),
        trial_mutex: tokio::sync::Mutex::new(()),
        wish_tx,
        trial_timeout: cfg.trial_timeout,
        watchdog_timeout: cfg.watchdog_timeout,
        birth_save_timeout: std::env::var("EVOLUTIO_BIRTH_SAVE_TIMEOUT_SECS")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(10)),
        thinking_pulse_interval: Duration::from_secs(20),
        relaunch_requested: AtomicBool::new(false),
        shutdown: shutdown.clone(),
    });

    // If an unproven frame update survived a restart, immediately arm its rollback watchdog (B5b).
    if let Some(wd) = pending_wd {
        arm_frame_watchdog(state.clone(), wd.new_life, wd.previous_life);
    }

    // If a birth was held waiting for its save before a restart, restore it immediately so
    // `/api/status` reports `phase: "save-held"` and `POST /api/birth` can resolve it.
    if let Some(held) = held_birth {
        let matches_cur = state.store.lock().unwrap().current_life_id() == held.parent_id;
        if matches_cur {
            resume_held_birth_on_boot(state.clone(), held).await;
        } else {
            state.store.lock().unwrap().clear_held_birth();
        }
    }

    wish::spawn_wish_loop(state.clone(), wish_rx, shutdown.clone());

    if cfg.enable_watcher {
        watcher::spawn_hand_edit_watcher(state.clone(), shutdown.clone());
    }

    let proxy_port = if cfg.mode == RunMode::Window {
        Some(
            proxy::start_refusing_proxy(play_addr.port(), keeper_addr.port(), shutdown.clone())
                .await?,
        )
    } else {
        None
    };

    let play_router = play_server::build_router(state.clone());
    let keeper_router = keeper::build_router(state.clone());

    let play_shutdown = shutdown.clone();
    tokio::spawn(async move {
        csp_stream::serve_with_csp(
            vec![play_listener],
            play_router,
            OriginKind::Play,
            play_shutdown,
        )
        .await;
    });

    let keeper_shutdown = shutdown.clone();
    tokio::spawn(async move {
        csp_stream::serve_with_csp(
            keeper_listeners,
            keeper_router,
            OriginKind::Keeper,
            keeper_shutdown,
        )
        .await;
    });

    let play_url = state.play_auth_url();
    let keeper_url = state.keeper_page_url("minds");

    Ok(RunningServers {
        state,
        play_addr,
        keeper_addr,
        play_url,
        keeper_url,
        proxy_port,
        shutdown,
    })
}
