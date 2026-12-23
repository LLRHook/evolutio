#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use evolutio::core_rebuild::{
    ALREADY_OPEN_EXIT_CODE, RELAUNCH_EXIT_CODE, cleanup_stale_startup_dirs, healthy_duration,
    is_already_open_error, join_within, peek_fallback_notice, relaunch_args,
    run_launcher_if_needed, run_launcher_loop, signal_core_closed, signal_core_healthy,
    signal_core_ready, write_child_startup_error,
};
use evolutio::embed::embedded_initial_tree;
use evolutio::paths::normalize_genome_path;
use evolutio::protocol::{ProtocolEvent, ProtocolParser};
use evolutio::store::{Store, check_data_dir_compatibility, now_epoch_ms};
use evolutio::watch::{GamePage, HealthyWatch, StuckPageWatch};
use evolutio::window::{NativeBootInfo, run_native_window, show_startup_error};
use evolutio::wish::request_save_before_transition;
use evolutio::{RunMode, ServeWindowController, ServerConfig, start_servers};
use tokio::sync::oneshot;

struct CliArgs {
    serve: bool,
    recover: bool,
    version: bool,
    self_test: bool,
    data_dir: Option<PathBuf>,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = CliArgs {
        serve: false,
        recover: false,
        version: false,
        self_test: false,
        data_dir: None,
    };

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "serve" => args.serve = true,
            "--recover" => args.recover = true,
            "--version" | "-V" => args.version = true,
            "--self-test" => args.self_test = true,
            "--data" => {
                let dir = it
                    .next()
                    .ok_or_else(|| "--data requires a directory path".to_string())?;
                args.data_dir = Some(PathBuf::from(dir));
            }
            "--help" | "-h" => {
                println!(
                    "Evolutio {}\n\nUsage:\n  evolutio [serve] [--data <dir>] [--recover] [--version] [--self-test]",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            other => return Err(format!("Unknown argument: {other}")),
        }
    }
    Ok(args)
}

fn run_self_test() -> Result<(), String> {
    let tree = embedded_initial_tree()?;
    if tree.is_empty() {
        return Err("embedded genome archive is empty".to_string());
    }
    if normalize_genome_path("../secret", false).is_ok()
        || normalize_genome_path("game/CON.js", false).is_ok()
    {
        return Err("path validator accepted forbidden path".to_string());
    }
    let mut parser = ProtocolParser::new();
    let sample = "<say>Ready</say>\n<done title=\"Test\">All good.</done>\n";
    let mut evs = Vec::new();
    for b in sample.as_bytes() {
        evs.extend(parser.feed_bytes(&[*b]));
    }
    evs.extend(parser.finish());
    if !evs
        .iter()
        .any(|e| matches!(e, ProtocolEvent::Done { title, .. } if title == "Test"))
    {
        return Err("protocol parser self-test failed".to_string());
    }
    let tmp = std::env::temp_dir().join(format!(
        "evolutio-selftest-{}",
        evolutio::security::random_hex(6)
    ));
    let store = Store::open(tmp.clone())?;
    if store.all_lives().is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("store failed to seed initial life".to_string());
    }
    drop(store);
    let _ = std::fs::remove_dir_all(&tmp);
    println!("self-test ok");
    Ok(())
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(2);
        }
    };

    if args.version {
        println!("evolutio {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if args.self_test {
        if let Err(e) = run_self_test() {
            eprintln!("self-test failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    let data_dir = args.data_dir.unwrap_or_else(Store::default_data_dir);
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let is_child = std::env::var_os("EVOLUTIO_CORE_CHILD").is_some();

    if let Err(msg) = check_data_dir_compatibility(&data_dir) {
        eprintln!("{msg}");
        if is_child {
            write_child_startup_error(&msg);
        } else if !args.serve {
            show_startup_error("Evolutio", &msg);
        }
        std::process::exit(1);
    }

    if let Some(exit_code) = run_launcher_if_needed(&data_dir, &raw_args) {
        std::process::exit(exit_code);
    }

    if let Some(msg) = peek_fallback_notice(&data_dir) {
        eprintln!("Evolutio: {msg}");
    }

    if args.serve {
        let mut cur_args = raw_args.clone();
        let mut initial_recover = args.recover;
        loop {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("build tokio runtime");
            let data_for_rt = data_dir.clone();
            let recover_this = initial_recover;
            let res = rt.block_on(async move {
                let cfg = ServerConfig::for_cli(data_for_rt.clone(), RunMode::Serve);
                let running = start_servers(cfg, Arc::new(ServeWindowController)).await?;
                cleanup_stale_startup_dirs(&data_for_rt);
                signal_core_ready();
                spawn_serve_healthy_monitor(running.shutdown.clone());
                let keeper_url = if recover_this {
                    running.state.keeper_page_url("recovery")
                } else {
                    running.keeper_url.clone()
                };
                println!("Evolutio {} (serve mode)", env!("CARGO_PKG_VERSION"));
                println!("Play:   {}", running.play_url);
                println!("Keeper: {}", keeper_url);
                println!(
                    "Note: serve mode is for development; a browser tab cannot be stopped from leaving the page."
                );

                wait_for_serve_shutdown(&running.shutdown).await;
                let relaunch = running.state.relaunch_requested.load(Ordering::SeqCst);
                Ok::<bool, String>(relaunch)
            });
            drop(rt);

            match res {
                Ok(true) if is_child => {
                    signal_core_closed();
                    std::process::exit(RELAUNCH_EXIT_CODE);
                }
                Ok(true) => {
                    cur_args = relaunch_args(&cur_args);
                    initial_recover = false;
                    if let Some(code) = run_launcher_loop(&data_dir, &cur_args) {
                        std::process::exit(code);
                    }
                }
                Ok(false) => {
                    signal_core_closed();
                    return;
                }
                Err(e) => {
                    eprintln!("Error: {e}");
                    let code = if is_already_open_error(&e) {
                        ALREADY_OPEN_EXIT_CODE
                    } else {
                        1
                    };
                    if is_child {
                        write_child_startup_error(&e);
                    }
                    std::process::exit(code);
                }
            }
        }
    }

    let relaunch_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let relaunch_for_bg = relaunch_flag.clone();
    let runtime_handle_slot: Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> =
        Arc::new(std::sync::Mutex::new(None));
    let runtime_handle_for_boot = runtime_handle_slot.clone();
    let shutdown_slot: Arc<std::sync::Mutex<Option<tokio_util::sync::CancellationToken>>> =
        Arc::new(std::sync::Mutex::new(None));
    let shutdown_for_boot = shutdown_slot.clone();

    let data_dir_win = data_dir.clone();
    // Native window mode: servers run on a background Tokio thread; tao/wry owns the main thread.
    // Ready is signalled to the launcher only once the window's page sends its first `/api/alive` heartbeat.
    let res = run_native_window(args.recover, move |window_control| {
        let (tx, rx) = oneshot::channel();
        let data_dir_bg = data_dir_win.clone();
        let shutdown_slot_inner = shutdown_for_boot.clone();
        let jh = std::thread::Builder::new()
            .name("evolutio-runtime".to_string())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("build tokio runtime");
                let rt_handle = rt.handle().clone();
                rt.block_on(async move {
                    let cfg = ServerConfig::for_cli(data_dir_bg.clone(), RunMode::Window);
                    match start_servers(cfg, window_control).await {
                        Ok(running) => {
                            cleanup_stale_startup_dirs(&data_dir_bg);
                            let play_url = running.play_url.clone();
                            let recovery_url = running.state.keeper_page_url("recovery");
                            let shutdown = running.shutdown.clone();
                            *shutdown_slot_inner.lock().unwrap() = Some(shutdown.clone());
                            let state_close = running.state.clone();
                            let state_relaunch = running.state.clone();
                            let handle_close = rt_handle.clone();

                            // Monitor for post-trial hangs in native window mode (B3).
                            spawn_stuck_page_monitor(running.state.clone(), shutdown.clone());
                            // Monitor BOTH page heartbeats AND window event loop for 5-min `healthy` (B1).
                            spawn_window_healthy_monitor(running.state.clone(), shutdown.clone());
                            // Catch SIGTERM / Ctrl+C so intentional termination marks `closed` cleanly.
                            spawn_window_signal_watcher(running.state.clone(), shutdown.clone());

                            tracing::info!(
                                play_port = running.play_addr.port(),
                                keeper_port = running.keeper_addr.port(),
                                "Evolutio servers listening"
                            );

                            let on_close_save: Box<dyn Fn() + Send + 'static> =
                                Box::new(move || {
                                    let (done_tx, done_rx) = std::sync::mpsc::channel();
                                    let st = state_close.clone();
                                    handle_close.spawn(async move {
                                        request_save_before_transition(&st).await;
                                        let _ = done_tx.send(());
                                    });
                                    let _ = done_rx.recv_timeout(Duration::from_millis(1400));
                                });

                            let _ = tx.send(Ok(NativeBootInfo {
                                state: running.state,
                                play_url,
                                recovery_url,
                                proxy_port: running.proxy_port,
                                data_dir: data_dir_bg,
                                on_close_save,
                            }));
                            shutdown.cancelled().await;
                            if state_relaunch.relaunch_requested.load(Ordering::SeqCst) {
                                relaunch_for_bg.store(true, Ordering::SeqCst);
                                state_relaunch.window_control.exit_for_relaunch();
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                        }
                    }
                });
            })
            .map_err(|e| format!("failed spawning runtime thread: {e}"))?;
        *runtime_handle_for_boot.lock().unwrap() = Some(jh);

        rx.blocking_recv()
            .map_err(|_| "runtime thread exited before servers started".to_string())?
    });

    // Ensure the background server thread stops and releases the data-folder `.lock` BEFORE
    // exiting or relaunching a new core process!
    if let Some(tok) = shutdown_slot.lock().unwrap().take() {
        tok.cancel();
    }
    let runtime_thread = runtime_handle_slot.lock().unwrap().take();
    let runtime_ended = runtime_thread.is_none_or(|jh| join_within(jh, Duration::from_secs(5)));

    if let Err(e) = res {
        eprintln!("Error: {e}");
        let code = if is_already_open_error(&e) {
            ALREADY_OPEN_EXIT_CODE
        } else {
            1
        };
        if is_child {
            // D1: A child core never shows a modal dialog before exiting; the launcher shows it.
            write_child_startup_error(&e);
        } else {
            show_startup_error("Evolutio", &e);
        }
        std::process::exit(code);
    }
    if relaunch_flag.load(Ordering::SeqCst) {
        signal_core_closed();
        if is_child {
            std::process::exit(RELAUNCH_EXIT_CODE);
        }
        if !runtime_ended {
            // Something still holds the world folder and only ends with this process. A fresh
            // process takes over; the launcher there waits a moment for the lock.
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe)
                    .args(relaunch_args(&raw_args))
                    .spawn();
            }
            std::process::exit(0);
        }
        // D3 + C: Built-in program switching to a rebuilt core reopens via the launcher without `--recover`.
        let next_args = relaunch_args(&raw_args);
        if let Some(code) = run_launcher_loop(&data_dir, &next_args) {
            std::process::exit(code);
        }
        // Fallback reverted all the way to built-in after an event loop already ran in this process:
        // start a clean built-in process (required on macOS/GTK where EventLoop is single-use).
        if let Ok(exe) = std::env::current_exe()
            && let Ok(st) = std::process::Command::new(exe).args(&next_args).status()
        {
            std::process::exit(st.code().unwrap_or(0));
        }
    }
}

async fn wait_for_serve_shutdown(shutdown: &tokio_util::sync::CancellationToken) {
    // Only a launched child core has EVOLUTIO_CORE_STATUS_FILE and needs to catch SIGTERM to
    // record `closed`. Installing a Tokio SIGTERM handler in the built-in process would persist
    // across `drop(rt)` and cause `run_launcher_loop` to ignore SIGTERM after a core relaunch!
    #[cfg(unix)]
    if std::env::var_os("EVOLUTIO_CORE_STATUS_FILE").is_some() {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    signal_core_closed();
                    shutdown.cancel();
                }
                _ = sigterm.recv() => {
                    signal_core_closed();
                    shutdown.cancel();
                }
                _ = shutdown.cancelled() => {}
            }
            return;
        }
    }
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            signal_core_closed();
            shutdown.cancel();
        }
        _ = shutdown.cancelled() => {}
    }
}

fn spawn_serve_healthy_monitor(shutdown: tokio_util::sync::CancellationToken) {
    tokio::spawn(async move {
        let target = healthy_duration();
        tokio::select! {
            _ = shutdown.cancelled() => {}
            _ = tokio::time::sleep(target) => {
                signal_core_healthy();
            }
        }
    });
}

/// Signals `healthy` ONLY after BOTH page heartbeats (`/api/alive`) AND the native window's own
/// event loop (`ping_window_loop`) have stayed responsive continuously for `healthy_duration()` (5 min).
fn spawn_window_healthy_monitor(
    state: Arc<evolutio::AppState>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    tokio::spawn(async move {
        let target = healthy_duration();
        let tick = (target / 4).clamp(Duration::from_millis(250), Duration::from_secs(2));
        let mut watch = HealthyWatch::default();

        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep(tick) => {
                    let last_alive = state.frame_health.lock().unwrap().last_alive_ms;
                    let page_ok = last_alive > 0 && now_epoch_ms().saturating_sub(last_alive) <= 12_000;
                    let wc = state.window_control.clone();
                    let loop_ok = tokio::task::spawn_blocking(move || wc.ping_window_loop())
                        .await
                        .unwrap_or(false);

                    if watch.tick(page_ok, loop_ok, std::time::Instant::now(), target) {
                        signal_core_healthy();
                        break;
                    }
                }
            }
        }
    });
}

fn spawn_window_signal_watcher(
    state: Arc<evolutio::AppState>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    // Only a launched child core needs a SIGTERM handler (to mark `closed`); keeping default
    // SIGTERM in the built-in process ensures `run_launcher_loop` still responds to SIGTERM.
    // The window loop says `closed` when it gets there: a frozen window never does, and counts.
    #[cfg(unix)]
    if std::env::var_os("EVOLUTIO_CORE_STATUS_FILE").is_some() {
        tokio::spawn(async move {
            use tokio::signal::unix::{SignalKind, signal};
            let mut sigterm = signal(SignalKind::terminate()).ok();
            tokio::select! {
                _ = shutdown.cancelled() => {}
                _ = tokio::signal::ctrl_c() => {
                    end_even_if_frozen();
                    shutdown.cancel();
                    state.window_control.exit_for_relaunch();
                }
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    end_even_if_frozen();
                    shutdown.cancel();
                    state.window_control.exit_for_relaunch();
                }
            }
        });
    } else {
        let _ = (state, shutdown);
    }
    #[cfg(not(unix))]
    {
        let _ = (state, shutdown);
    }
}

/// A frozen window loop never gets to close. Someone who asked this process to end must not be
/// left with a dead window that keeps the world folder locked, so it ends anyway, as unfinished.
#[cfg(unix)]
fn end_even_if_frozen() {
    let _ = std::thread::Builder::new()
        .name("evolutio-end".to_string())
        .spawn(|| {
            std::thread::sleep(Duration::from_secs(10));
            std::process::exit(1);
        });
}

/// Detects a frozen or crashed play page outside trials (e.g. a loop that starts after the 3s trial)
/// and recreates the webview cleanly on the last good version (B3).
fn spawn_stuck_page_monitor(
    state: Arc<evolutio::AppState>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    tokio::spawn(async move {
        let mut watch = StuckPageWatch::default();
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep(StuckPageWatch::TICK) => {
                    if state.trial_waiting_hidden.load(Ordering::Relaxed) {
                        continue;
                    }
                    let page = if state.keeper_shown.load(Ordering::Relaxed) {
                        GamePage::NotShown
                    } else if state.sse_clients.load(Ordering::Relaxed) > 0 {
                        GamePage::Here
                    } else {
                        GamePage::Missing
                    };
                    let last_alive = state.frame_health.lock().unwrap().last_alive_ms;
                    if watch.tick(page, last_alive) {
                        tracing::warn!("Play page stopped sending heartbeats; recreating webview.");
                        state.window_control.recreate_play_url(state.play_auth_url());
                    }
                }
            }
        }
    });
}
