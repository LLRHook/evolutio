#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use evolutio::embed::embedded_initial_tree;
use evolutio::paths::normalize_genome_path;
use evolutio::protocol::{ProtocolEvent, ProtocolParser};
use evolutio::store::{Store, now_epoch_ms};
use evolutio::window::{NativeBootInfo, run_native_window};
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

    if args.serve {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        let res = rt.block_on(async move {
            let cfg = ServerConfig::for_cli(data_dir, RunMode::Serve);
            let running = start_servers(cfg, Arc::new(ServeWindowController)).await?;
            let keeper_url = if args.recover {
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

            let _ = tokio::signal::ctrl_c().await;
            running.shutdown.cancel();
            Ok::<(), String>(())
        });
        if let Err(e) = res {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
        return;
    }

    // Native window mode: servers run on a background Tokio thread; tao/wry owns the main thread.
    let res = run_native_window(args.recover, move |window_control| {
        let (tx, rx) = oneshot::channel();
        let data_dir_bg = data_dir.clone();
        std::thread::Builder::new()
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
                            let play_url = running.play_url.clone();
                            let recovery_url = running.state.keeper_page_url("recovery");
                            let shutdown = running.shutdown.clone();
                            let state_close = running.state.clone();
                            let handle_close = rt_handle.clone();

                            // Monitor for post-trial hangs in native window mode (B3).
                            spawn_stuck_page_monitor(running.state.clone(), shutdown.clone());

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
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                        }
                    }
                });
            })
            .map_err(|e| format!("failed spawning runtime thread: {e}"))?;

        rx.blocking_recv()
            .map_err(|_| "runtime thread exited before servers started".to_string())?
    });

    if let Err(e) = res {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

/// Detects a frozen play page outside trials (e.g. a loop that starts after the 3s trial)
/// and recreates the webview cleanly on the last good version (B3).
fn spawn_stuck_page_monitor(
    state: Arc<evolutio::AppState>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    tokio::spawn(async move {
        let mut last_recreate_ms = 0u64;
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    if state.trial_waiting_hidden.load(Ordering::Relaxed) {
                        continue;
                    }
                    let sse_connected = state.sse_clients.load(Ordering::Relaxed) > 0;
                    let last_alive = state.frame_health.lock().unwrap().last_alive_ms;
                    let now = now_epoch_ms();
                    // Only treat as stuck when play SSE is still open (so we're not on keeper)
                    // AND heartbeats were seen before AND have now stopped for >12 seconds.
                    if sse_connected
                        && last_alive > 0
                        && now.saturating_sub(last_alive) > 12_000
                        && now.saturating_sub(last_recreate_ms) > 15_000
                    {
                        last_recreate_ms = now;
                        tracing::warn!("Play page stopped sending heartbeats; recreating webview.");
                        state.window_control.recreate_play_url(state.play_auth_url());
                    }
                }
            }
        }
    });
}
