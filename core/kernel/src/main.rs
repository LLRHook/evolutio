use std::path::PathBuf;
use std::sync::Arc;

use evolutio::embed::embedded_initial_tree;
use evolutio::paths::normalize_genome_path;
use evolutio::protocol::{ProtocolEvent, ProtocolParser};
use evolutio::store::Store;
use evolutio::window::run_native_window;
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
    // 1. Embedded archive unpacks cleanly.
    let tree = embedded_initial_tree()?;
    if tree.is_empty() {
        return Err("embedded genome archive is empty".to_string());
    }
    // 2. Path guard rejects traversal and Windows device names.
    if normalize_genome_path("../secret", false).is_ok()
        || normalize_genome_path("game/CON.js", false).is_ok()
    {
        return Err("path validator accepted forbidden path".to_string());
    }
    // 3. Streaming protocol parser handles split chunks.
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
    // 4. Temporary store initializes cleanly.
    let tmp = std::env::temp_dir().join(format!(
        "evolutio-selftest-{}",
        evolutio::security::random_hex(6)
    ));
    let store = Store::open(tmp.clone())?;
    if store.all_lives().is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("store failed to seed initial life".to_string());
    }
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
                running.state.keeper_auth_url("recovery")
            } else {
                running.keeper_url.clone()
            };
            println!("Evolutio {} (serve mode)", env!("CARGO_PKG_VERSION"));
            println!("Play:   {}", running.play_url);
            println!("Keeper: {}", keeper_url);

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
        std::thread::Builder::new()
            .name("evolutio-runtime".to_string())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("build tokio runtime");
                rt.block_on(async move {
                    let cfg = ServerConfig::for_cli(data_dir, RunMode::Window);
                    match start_servers(cfg, window_control).await {
                        Ok(running) => {
                            let play_url = running.play_url.clone();
                            let recovery_url = running.state.keeper_auth_url("recovery");
                            let shutdown = running.shutdown.clone();
                            tracing::info!(
                                play_port = running.play_addr.port(),
                                keeper_port = running.keeper_addr.port(),
                                "Evolutio servers listening"
                            );
                            let _ = tx.send(Ok((running.state, play_url, recovery_url)));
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
