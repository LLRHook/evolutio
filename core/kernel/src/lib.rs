pub mod embed;
pub mod keeper;
pub mod minds;
pub mod paths;
pub mod play_server;
pub mod protocol;
pub mod secrets;
pub mod security;
pub mod store;
pub mod vendor;
pub mod watcher;
pub mod window;
pub mod wish;

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::secrets::SecretStore;
use crate::security::{OriginGuard, OriginKind};
use crate::store::{MindConfig, Store, now_epoch_ms};
use crate::vendor::DEFAULT_JSDELIVR_BASE;
use crate::wish::{ActiveWishInfo, ProbeReport, QueuedWish, WishCommand};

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
    fn open_external_url(&self, url: String) -> bool;
}

pub struct ServeWindowController;

impl WindowController for ServeWindowController {
    fn open_keeper_url(&self, _url: String) -> bool {
        false
    }
    fn open_play_url(&self, _url: String) -> bool {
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
    pub ask_timestamps: VecDeque<Instant>,
    pub game_wish_timestamps: VecDeque<Instant>,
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

    pub fn try_consume_ask(&mut self, max_per_hour: u32) -> bool {
        Self::prune(&mut self.ask_timestamps);
        if self.ask_timestamps.len() >= max_per_hour as usize {
            return false;
        }
        self.ask_timestamps.push_back(Instant::now());
        true
    }

    pub fn try_consume_game_wish(&mut self, max_per_hour: u32) -> bool {
        if max_per_hour == 0 {
            return false;
        }
        Self::prune(&mut self.game_wish_timestamps);
        if self.game_wish_timestamps.len() >= max_per_hour as usize {
            return false;
        }
        self.game_wish_timestamps.push_back(Instant::now());
        true
    }
}

#[derive(Default)]
pub struct WishCoordinator {
    pub active: Option<ActiveWishInfo>,
    pub queue: VecDeque<QueuedWish>,
    pub cancel: Option<CancellationToken>,
    pub ask_waiter: Option<(String, oneshot::Sender<String>)>,
    pub choose_waiter: Option<(String, oneshot::Sender<String>)>,
    pub probe_waiters: HashMap<String, oneshot::Sender<ProbeReport>>,
    pub save_waiter: Option<oneshot::Sender<()>>,
}

pub struct AppState {
    pub store: Mutex<Store>,
    pub secrets: SecretStore,
    pub http_client: reqwest::Client,
    pub vendor_mirror: String,
    pub play_guard: Arc<OriginGuard>,
    pub keeper_guard: Arc<OriginGuard>,
    pub mode: RunMode,
    pub window_control: Arc<dyn WindowController>,
    pub events_tx: broadcast::Sender<SseEvent>,
    pub sse_clients: AtomicUsize,
    pub frame_health: Mutex<FrameHealth>,
    pub rate_limits: Mutex<RateTracker>,
    pub wish_coord: tokio::sync::Mutex<WishCoordinator>,
    pub wish_tx: mpsc::UnboundedSender<WishCommand>,
    pub trial_timeout: Duration,
    pub watchdog_timeout: Duration,
}

impl AppState {
    pub fn emit(&self, event: &str, data: serde_json::Value) {
        let _ = self.events_tx.send(SseEvent {
            event: event.to_string(),
            data,
        });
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
        let mut health = self.frame_health.lock().unwrap();
        health.last_alive_ms = now;
        if let Some(l) = reported_life {
            health.last_alive_life = Some(l.to_string());
        }

        if let Some(expected_life) = health.watchdog_life.clone() {
            let disarms = match reported_life {
                Some(l) if !l.is_empty() => l == expected_life,
                // If an evolved frame omits life id, accept heartbeats after reload grace window.
                _ => now >= health.watchdog_birth_ms.saturating_add(500),
            };
            if disarms {
                if let Some(cancel) = health.watchdog_cancel.take() {
                    cancel.cancel();
                }
                health.watchdog_life = None;
            }
        }
    }

    pub fn active_mind(&self) -> Option<(MindConfig, Option<String>)> {
        let store = self.store.lock().unwrap();
        let file = store.load_minds().ok()?;
        let active_id = file.active.as_deref()?;
        let cfg = file.minds.into_iter().find(|m| m.id == active_id)?;
        let key = self.secrets.get_key(&cfg.id, &cfg.base_url);
        Some((cfg, key))
    }

    pub fn keeper_auth_url(&self, page: &str) -> String {
        let safe_page = match page {
            "minds" | "limits" | "recovery" | "seeds" | "core" => page,
            _ => "minds",
        };
        let token = self.keeper_guard.mint_token();
        format!(
            "http://127.0.0.1:{}/_auth?token={}&next=/{}",
            self.keeper_guard.port, token, safe_page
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
            trial_timeout: Duration::from_secs(20),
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
    pub shutdown: CancellationToken,
}

pub async fn start_servers(
    cfg: ServerConfig,
    window_control: Arc<dyn WindowController>,
) -> Result<RunningServers, String> {
    let store = Store::open(cfg.data_dir.clone())?;

    // Bind play port: try fixed port, then remembered port, then ephemeral port 0.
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

    let keeper_listener = TcpListener::bind(("127.0.0.1", cfg.fixed_keeper_port.unwrap_or(0)))
        .await
        .map_err(|e| format!("failed binding keeper port: {e}"))?;
    let keeper_addr = keeper_listener
        .local_addr()
        .map_err(|e| format!("keeper local_addr: {e}"))?;

    let play_guard = Arc::new(OriginGuard::new(OriginKind::Play, play_addr.port()));
    let keeper_guard = Arc::new(OriginGuard::new(OriginKind::Keeper, keeper_addr.port()));

    let http_client = reqwest::Client::builder()
        .user_agent(format!("Evolutio/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("http client init failed: {e}"))?;

    let (events_tx, _) = broadcast::channel(256);
    let (wish_tx, wish_rx) = mpsc::unbounded_channel();

    let state = Arc::new(AppState {
        store: Mutex::new(store),
        secrets: SecretStore::new(cfg.data_dir, cfg.allow_keychain),
        http_client,
        vendor_mirror: cfg
            .vendor_mirror
            .unwrap_or_else(|| DEFAULT_JSDELIVR_BASE.to_string()),
        play_guard,
        keeper_guard,
        mode: cfg.mode,
        window_control,
        events_tx,
        sse_clients: AtomicUsize::new(0),
        frame_health: Mutex::new(FrameHealth::default()),
        rate_limits: Mutex::new(RateTracker::default()),
        wish_coord: tokio::sync::Mutex::new(WishCoordinator::default()),
        wish_tx,
        trial_timeout: cfg.trial_timeout,
        watchdog_timeout: cfg.watchdog_timeout,
    });

    let shutdown = CancellationToken::new();

    // Start wish coordinator loop.
    wish::spawn_wish_loop(state.clone(), wish_rx, shutdown.clone());

    // Start hand-edit watcher if enabled.
    if cfg.enable_watcher {
        watcher::spawn_hand_edit_watcher(state.clone(), shutdown.clone());
    }

    let play_router = play_server::build_router(state.clone());
    let keeper_router = keeper::build_router(state.clone());

    let play_shutdown = shutdown.clone();
    tokio::spawn(async move {
        let _ = axum::serve(play_listener, play_router)
            .with_graceful_shutdown(async move {
                play_shutdown.cancelled().await;
            })
            .await;
    });

    let keeper_shutdown = shutdown.clone();
    tokio::spawn(async move {
        let _ = axum::serve(keeper_listener, keeper_router)
            .with_graceful_shutdown(async move {
                keeper_shutdown.cancelled().await;
            })
            .await;
    });

    let play_url = state.play_auth_url();
    let keeper_url = state.keeper_auth_url("minds");

    Ok(RunningServers {
        state,
        play_addr,
        keeper_addr,
        play_url,
        keeper_url,
        shutdown,
    })
}
