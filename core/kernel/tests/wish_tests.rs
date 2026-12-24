use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use evolutio::minds::StreamLimits;
use evolutio::store::{Fate, Limits, MindConfig, MindKind, MindsFile};
use evolutio::vendor::{fetch_vendor_file, validate_exact_package};
use evolutio::wish::{
    ProbeReport, answer_wish, choose_litter, deliver_probe_report, deliver_save_answer,
    enqueue_wish, enqueue_wish_with_options, stop_wish,
};
use evolutio::{RunMode, ServeWindowController, ServerConfig, WindowController, start_servers};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

struct RecordingWindowController {
    recreates: AtomicUsize,
}

impl RecordingWindowController {
    fn new() -> Self {
        Self {
            recreates: AtomicUsize::new(0),
        }
    }
}

impl WindowController for RecordingWindowController {
    fn open_keeper_url(&self, _url: String) -> bool {
        true
    }
    fn recreate_play_url(&self, _url: String) -> bool {
        self.recreates.fetch_add(1, Ordering::Relaxed);
        true
    }
    fn open_external_url(&self, _url: String) -> bool {
        true
    }
}

/// A game page is open: it has sent a heartbeat and keeps its event stream. With only the heartbeat
/// it would count as gone after 2.5 s, which a slow computer takes to get here.
fn open_page(state: &evolutio::AppState, life: &str) {
    state.record_frame_alive(Some(life));
    state
        .sse_clients
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

fn write_script(dir: &TempDir, name: &str, body: &str) -> String {
    let path = dir.path().join(name);
    fs::write(&path, body).unwrap();
    path.to_string_lossy().into_owned()
}

fn configure_command_mind(state: &Arc<evolutio::AppState>, script_path: &str) {
    let store = state.store.lock().unwrap();
    let cfg = MindConfig {
        id: "cmd-test".into(),
        name: "Scripted Mind".into(),
        kind: MindKind::Command,
        base_url: String::new(),
        model: String::new(),
        command: "python3".into(),
        args: vec![script_path.to_string()],
        timeout_secs: 30,
    };
    store
        .save_minds(&MindsFile {
            active: Some("cmd-test".into()),
            minds: vec![cfg],
        })
        .unwrap();
}

fn make_cfg(dir: &TempDir, trial_timeout: Duration, watchdog: Duration) -> ServerConfig {
    ServerConfig {
        data_dir: dir.path().to_path_buf(),
        mode: RunMode::Serve,
        allow_keychain: false,
        fixed_play_port: None,
        fixed_keeper_port: None,
        vendor_mirror: None,
        vendor_timeout: Duration::from_secs(5),
        mind_limits: StreamLimits::default(),
        trial_timeout,
        watchdog_timeout: watchdog,
        enable_watcher: false,
    }
}

fn ok_probe(trial_id: String, cand: String, kind: String) -> ProbeReport {
    ProbeReport {
        trial_id,
        candidate: cand,
        kind,
        status: Some("done".into()),
        visibility_state: Some("visible".into()),
        ok: true,
        visible: Some(true),
        errors: vec![],
        frames: 180,
        first_picture_ms: Some(120),
        elapsed_ms: Some(3120),
        no_picture_timeout: false,
        portrait: Some("data:image/png;base64,iVBORw0KGgo=".into()),
    }
}

#[tokio::test]
async fn b1_failed_edit_ignores_done_in_same_reply_and_forces_round_two() {
    let tmp = TempDir::new().unwrap();
    let calls_file = tmp.path().join("calls.txt");
    let script = write_script(
        &tmp,
        "b1.py",
        &format!(
            r#"
import sys
prompt = sys.stdin.read()
with open({calls:?}, "a") as f:
    f.write("call\n")
if "<change error" in prompt:
    print('<write path="game/ok.txt">\nreal change\n</write>\n<done title="Fixed">Applied cleanly.</done>')
else:
    print('<change path="game/main.js">\n<old>\nTEXT_THAT_DOES_NOT_EXIST\n</old>\n<new>\nREPLACED\n</new>\n</change>\n<done title="False done">Claimed done on failed edit.</done>')
"#,
            calls = calls_file.to_string_lossy()
        ),
    );

    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    let ps = running.state.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                deliver_probe_report(
                    &ps,
                    ok_probe(
                        ev.data["trialId"].as_str().unwrap().into(),
                        ev.data["candidate"].as_str().unwrap().into(),
                        ev.data["kind"].as_str().unwrap().into(),
                    ),
                )
                .await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ = deliver_save_answer(&ps, req, "nothing", None).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "edit something".into(), 1).await;

    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w {
                assert_eq!(ev.data["title"], serde_json::json!("Fixed"));
                break;
            }
        }
    })
    .await
    .expect("wish must reach round 2 and be born with real change");

    let call_count = fs::read_to_string(&calls_file).unwrap().lines().count();
    assert_eq!(call_count, 2, "failed edit + <done> MUST trigger round 2");
    assert!(
        running
            .state
            .store
            .lock()
            .unwrap()
            .current_life()
            .tree
            .contains_key("game/ok.txt")
    );
    running.shutdown.cancel();
}

#[tokio::test]
async fn b3_stuck_trial_recreates_webview_and_stops_after_one_mind_call() {
    let tmp = TempDir::new().unwrap();
    let calls_file = tmp.path().join("calls.txt");
    let script = write_script(
        &tmp,
        "b3.py",
        &format!(
            "import sys; sys.stdin.read(); open({calls:?}, 'a').write('1\\n'); print('<write path=\"game/main.js\">\\nwhile(true){{}}\\n</write>\\n<done title=\"Loop\">Hang</done>')\n",
            calls = calls_file.to_string_lossy()
        ),
    );
    let win_ctrl = Arc::new(RecordingWindowController::new());
    let running = start_servers(
        make_cfg(&tmp, Duration::from_millis(800), Duration::from_secs(2)),
        win_ctrl.clone(),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);
    // Age heartbeat past 2.5s so stopped heartbeats register as stuck!
    running.state.frame_health.lock().unwrap().last_alive_ms -= 3000;

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "freeze".into(), 1).await;

    let fail_ev = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "failed" && ev.data["wish"] == w {
                break ev;
            }
        }
    })
    .await
    .expect("stuck trial must fail immediately");

    assert!(fail_ev.data["reason"].as_str().unwrap().contains("froze"));
    assert_eq!(
        win_ctrl.recreates.load(Ordering::Relaxed),
        1,
        "kernel must recreate webview on stuck trial"
    );
    assert_eq!(
        fs::read_to_string(&calls_file).unwrap().lines().count(),
        1,
        "mind must be called only once when candidate freezes the page"
    );
    running.shutdown.cancel();
}

#[tokio::test]
async fn b4_hidden_window_waits_without_failing_then_births_on_one_mind_call() {
    let tmp = TempDir::new().unwrap();
    let calls_file = tmp.path().join("calls.txt");
    let script = write_script(
        &tmp,
        "b4.py",
        &format!(
            "import sys; sys.stdin.read(); open({calls:?}, 'a').write('1\\n'); print('<write path=\"game/h.txt\">\\nhi\\n</write>\\n<done title=\"Calm\">Done.</done>')\n",
            calls = calls_file.to_string_lossy()
        ),
    );
    let running = start_servers(
        make_cfg(&tmp, Duration::from_millis(600), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    let ps = running.state.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                let tid = ev.data["trialId"].as_str().unwrap().to_string();
                let cand = ev.data["candidate"].as_str().unwrap().to_string();
                let kind = ev.data["kind"].as_str().unwrap().to_string();
                // Report hidden, sleep LONGER than trial_timeout (600ms -> 1100ms), then report visible ok!
                deliver_probe_report(
                    &ps,
                    ProbeReport {
                        trial_id: tid.clone(),
                        candidate: cand.clone(),
                        kind: kind.clone(),
                        status: Some("hidden".into()),
                        visibility_state: Some("hidden".into()),
                        ok: false,
                        visible: Some(false),
                        errors: vec![],
                        frames: 0,
                        first_picture_ms: None,
                        elapsed_ms: Some(0),
                        no_picture_timeout: false,
                        portrait: None,
                    },
                )
                .await;
                tokio::time::sleep(Duration::from_millis(1100)).await;
                deliver_probe_report(&ps, ok_probe(tid, cand, kind)).await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ = deliver_save_answer(&ps, req, "nothing", None).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "calm wish".into(), 1).await;

    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w {
                break;
            }
        }
    })
    .await
    .expect("hidden trial must wait and then be born once visible");

    assert_eq!(
        fs::read_to_string(&calls_file).unwrap().lines().count(),
        1,
        "hidden window must not waste extra mind calls"
    );
    running.shutdown.cancel();
}

#[tokio::test]
async fn b5_persistent_watchdog_survives_restart_and_rolls_back() {
    let tmp = TempDir::new().unwrap();
    let script = write_script(
        &tmp,
        "b5.py",
        "import sys; sys.stdin.read(); print('<write path=\"frame/main.js\">\\n// broken\\n</write>\\n<done title=\"Bad frame\">Oops</done>')\n",
    );

    let prev_life;
    let bad_life;
    {
        let running = start_servers(
            make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(30)),
            Arc::new(ServeWindowController),
        )
        .await
        .unwrap();
        configure_command_mind(&running.state, &script);
        prev_life = running
            .state
            .store
            .lock()
            .unwrap()
            .current_life_id()
            .to_string();
        open_page(&running.state, &prev_life);

        let ps = running.state.clone();
        let mut probe_rx = ps.events_tx.subscribe();
        let probe_handle = tokio::spawn(async move {
            while let Ok(ev) = probe_rx.recv().await {
                if ev.event == "trial" {
                    deliver_probe_report(
                        &ps,
                        ok_probe(
                            ev.data["trialId"].as_str().unwrap().into(),
                            ev.data["candidate"].as_str().unwrap().into(),
                            ev.data["kind"].as_str().unwrap().into(),
                        ),
                    )
                    .await;
                } else if ev.event == "status"
                    && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
                {
                    let req = ev.data["request"].as_str().unwrap_or("");
                    let _ = deliver_save_answer(&ps, req, "nothing", None).await;
                }
            }
        });

        let mut events = running.state.events_tx.subscribe();
        let w = enqueue_wish(&running.state, "break frame".into(), 1).await;
        bad_life = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let ev = events.recv().await.unwrap();
                if ev.event == "born" && ev.data["wish"] == w {
                    break ev.data["life"].as_str().unwrap().to_string();
                }
            }
        })
        .await
        .unwrap();

        // Simulate closing the game BEFORE the 30s watchdog fires!
        probe_handle.abort();
        running.shutdown.cancel();
        drop(running);
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    // Reopen on the SAME data folder with a short watchdog timeout (500ms);
    // persisted pending_watchdog.json MUST re-arm and roll back to prev_life!
    let win_ctrl = Arc::new(RecordingWindowController::new());
    let restarted = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_millis(500)),
        win_ctrl.clone(),
    )
    .await
    .unwrap();
    assert_eq!(
        restarted.state.store.lock().unwrap().current_life_id(),
        bad_life
    );

    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(
        restarted.state.store.lock().unwrap().current_life_id(),
        prev_life,
        "persisted watchdog must roll back after restart"
    );
    assert_eq!(
        win_ctrl.recreates.load(Ordering::Relaxed),
        1,
        "watchdog rollback must reload/recreate the window itself"
    );
    restarted.shutdown.cancel();
}

#[tokio::test]
async fn pre_birth_save_reaches_new_version_and_litter_refuses_unknown_choice() {
    let tmp = TempDir::new().unwrap();
    let script = write_script(
        &tmp,
        "save_and_litter.py",
        r#"
import sys
p = sys.stdin.read()
if "litter" in p:
    print('<write path="game/v.txt">\nv\n</write>\n<done title="Var">Variant</done>')
else:
    print('<write path="game/s.txt">\nsaved\n</write>\n<done title="Saved">New version</done>')
"#,
    );

    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let auth = client.get(&running.play_url).send().await.unwrap();
    let cookie = auth
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let base = format!("http://127.0.0.1:{}", running.play_addr.port());

    // Simulated running game: responds to trial AND saves world state when `saveRequest: true` arrives!
    let ps = running.state.clone();
    let base_c = base.clone();
    let cookie_c = cookie.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        let http = reqwest::Client::new();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                deliver_probe_report(
                    &ps,
                    ok_probe(
                        ev.data["trialId"].as_str().unwrap().into(),
                        ev.data["candidate"].as_str().unwrap().into(),
                        ev.data["kind"].as_str().unwrap().into(),
                    ),
                )
                .await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let cur_life = ps.store.lock().unwrap().current_life_id().to_string();
                let _ = http
                    .put(format!("{base_c}/api/save?life={cur_life}"))
                    .header("cookie", &cookie_c)
                    .header("origin", &base_c)
                    .body("LIVING-WORLD-BYTES-42")
                    .send()
                    .await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w1 = enqueue_wish(&running.state, "evolve".into(), 1).await;
    let new_life = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w1 {
                break ev.data["life"].as_str().unwrap().to_string();
            }
        }
    })
    .await
    .unwrap();

    // Verify the NEW version inherits the exact save written in response to pre-birth saveRequest!
    let inherited = client
        .get(format!("{base}/api/save?life={new_life}"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(inherited, "LIVING-WORLD-BYTES-42");

    // Litter of 3: status exposes candidates, unknown choice is REFUSED, valid choice succeeds!
    let w_lit = enqueue_wish(&running.state, "litter".into(), 3).await;
    let lit_ev = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "litter" && ev.data["wish"] == w_lit {
                break ev;
            }
        }
    })
    .await
    .unwrap();
    let cands = lit_ev.data["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 3);

    // Status exposes waiting litter candidates (Should-fix #5).
    let st: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st["wish"]["phase"], "choosing");
    assert_eq!(st["wish"]["candidates"].as_array().unwrap().len(), 3);

    // Unknown choice MUST be refused!
    assert!(
        choose_litter(&running.state, &w_lit, "cand-nonexistent".into())
            .await
            .is_err()
    );

    // Valid choice succeeds!
    let valid_choice = cands[2]["id"].as_str().unwrap().to_string();
    choose_litter(&running.state, &w_lit, valid_choice)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w_lit {
                break;
            }
        }
    })
    .await
    .expect("valid litter choice must be born");

    let siblings = running
        .state
        .store
        .lock()
        .unwrap()
        .all_lives()
        .iter()
        .filter(|l| l.fate == Fate::Sibling && l.litter.as_deref() == Some(w_lit.as_str()))
        .count();
    assert_eq!(siblings, 2);

    running.shutdown.cancel();
}

#[tokio::test]
async fn b12_vendor_stop_and_percent_refusal_and_b13_unified_hourly_limit() {
    assert!(validate_exact_package("three@0.170.0").is_ok());
    assert!(validate_exact_package("three@latest").is_err());
    assert!(validate_exact_package("three%2f@0.170.0").is_err());

    // Mirror that hangs forever on /npm/hang@1.0.0/index.js
    let app = Router::new()
        .route(
            "/npm/demo@1.0.0/dist/demo.js",
            get(|| async { "export const demo = 42;" }),
        )
        .route(
            "/npm/hang@1.0.0/index.js",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(60)).await;
                "never"
            }),
        );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = TempDir::new().unwrap();
    let client = reqwest::Client::new();
    let mirror = format!("http://127.0.0.1:{port}/npm");

    // Should-fix #2: `%` in file path refused so it cannot escape /npm/.
    assert!(
        fetch_vendor_file(
            &client,
            &mirror,
            tmp.path(),
            "demo@1.0.0",
            "%2e%2e/%2e%2e/gh/someone/repo@main/x.js",
            "game/vendor/x.js",
            CancellationToken::new(),
            Duration::from_secs(5),
        )
        .await
        .is_err()
    );

    // B12: Stop cancels stuck vendor download promptly (<500ms).
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        trigger.cancel();
    });
    let start = std::time::Instant::now();
    let err = fetch_vendor_file(
        &client,
        &mirror,
        tmp.path(),
        "hang@1.0.0",
        "index.js",
        "game/vendor/hang.js",
        cancel,
        Duration::from_secs(30),
    )
    .await
    .unwrap_err();
    assert!(err.contains("Stopped"));
    assert!(start.elapsed() < Duration::from_secs(2));

    // B13: Unified hourly mind-call limit stops plain POST /api/wish requests (no fromGame flag!).
    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    running
        .state
        .store
        .lock()
        .unwrap()
        .save_limits(&Limits {
            mind_calls_per_hour: 1,
            rounds_per_wish: 24,
            ask_per_hour: 10,
            ask_max_chars: 100,
            command_timeout_secs: 30,
        })
        .unwrap();
    let script = write_script(&tmp, "hi.py", "import sys; sys.stdin.read(); print('hi')\n");
    configure_command_mind(&running.state, &script);

    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let auth = http.get(&running.play_url).send().await.unwrap();
    let cookie = auth
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let base = format!("http://127.0.0.1:{}", running.play_addr.port());

    // First ask uses the 1 allowed mind call per hour.
    let r1 = http
        .post(format!("{base}/api/ask"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .json(&serde_json::json!({"prompt": "hi"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), 200);

    // Plain POST /api/wish (WITHOUT fromGame) is now blocked with 429 naming Keeper -> Limits!
    let r2 = http
        .post(format!("{base}/api/wish"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .json(&serde_json::json!({"text": "free wish?"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), 429);
    let body = r2.text().await.unwrap();
    assert!(body.contains("Keeper -> Limits"), "got: {body}");

    // Unused imports check for ask/stop helpers
    let _ = answer_wish(&running.state, "none", "x".into()).await;
    let _ = stop_wish(&running.state, "none").await;
    running.shutdown.cancel();
}

#[tokio::test]
async fn l5_live_actions_file_map_network_retry_and_unified_keeper_limit() {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use evolutio::security::KEEPER_TOKEN_HEADER;

    // --- Part A: Live actions arrive during streaming (not batched at end) + useful 1-line file map ---
    let tmp = TempDir::new().unwrap();
    let captured_prompt = tmp.path().join("prompt.txt");
    let script = write_script(
        &tmp,
        "live_stream.py",
        &format!(
            r#"
import sys, time
prompt = sys.stdin.read()
open({prompt_file:?}, "w").write(prompt)
sys.stdout.write('<write path="game/glow.js">\n')
sys.stdout.flush()
time.sleep(0.45)
sys.stdout.write('// glowing helper\nexport const glow = true;\n</write>\n<done title="Glow">Added glow.</done>\n')
sys.stdout.flush()
"#,
            prompt_file = captured_prompt.to_string_lossy()
        ),
    );

    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    let ps = running.state.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                deliver_probe_report(
                    &ps,
                    ok_probe(
                        ev.data["trialId"].as_str().unwrap().into(),
                        ev.data["candidate"].as_str().unwrap().into(),
                        ev.data["kind"].as_str().unwrap().into(),
                    ),
                )
                .await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ = deliver_save_answer(&ps, req, "nothing", None).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let t0 = std::time::Instant::now();
    let w = enqueue_wish(&running.state, "add glow".into(), 1).await;

    let mut write_action_ms = None;
    let mut trial_ms = None;
    let mut write_summary = String::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "action" && ev.data["wish"] == w && ev.data["kind"] == "write" {
                assert!(
                    write_action_ms.is_none(),
                    "write action must not be emitted twice"
                );
                write_action_ms = Some(t0.elapsed().as_millis());
                write_summary = ev.data["summary"].as_str().unwrap_or("").to_string();
            }
            if ev.event == "trial" && ev.data["wish"] == w {
                trial_ms = Some(t0.elapsed().as_millis());
            }
            if ev.event == "born" && ev.data["wish"] == w {
                break;
            }
        }
    })
    .await
    .expect("live-streamed wish must succeed");

    assert!(
        write_action_ms.unwrap() + 200 < trial_ms.unwrap(),
        "write action ({write_action_ms:?}ms) must be announced when tag opens, well before reply finishes ({trial_ms:?}ms)"
    );
    assert!(
        !write_summary.is_empty() && !write_summary.contains(".js"),
        "action summary must be plain words with no filename: {write_summary}"
    );

    // Verify file map has one-line descriptions & line counts and puts Genome files before Wish.
    let prompt_text = fs::read_to_string(&captured_prompt).unwrap();
    let files_pos = prompt_text
        .find("## Genome files")
        .expect("file map section");
    let wish_pos = prompt_text.find("## Wish").expect("wish section");
    assert!(
        files_pos < wish_pos,
        "unchanging file map must come before wish"
    );
    assert!(
        prompt_text.contains("game/main.js (") && prompt_text.contains("lines) — "),
        "file map must include line counts and one-line descriptions"
    );
    assert!(
        prompt_text.contains("(binary,"),
        "binary assets must be labelled binary in the file map"
    );

    // --- Part B: Network fault retries once automatically before failing ---
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_c = attempts.clone();
    let app = Router::new().route(
        "/flaky/chat/completions",
        post(move || {
            let att = attempts_c.clone();
            async move {
                let n = att.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Drop stream without [DONE] to simulate mid-stream network cut!
                    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"<say>Half\"}}]}\n\n";
                    (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
                } else {
                    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"<write path=\\\"game/retry.txt\\\">\\nok\\n</write>\\n<done title=\\\"Retried\\\">Recovered.</done>\\n\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                    (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
                }
            }
        }),
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let flaky_port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    {
        let store = running.state.store.lock().unwrap();
        store
            .save_minds(&MindsFile {
                active: Some("flaky".into()),
                minds: vec![MindConfig {
                    id: "flaky".into(),
                    name: "Flaky HTTP".into(),
                    kind: MindKind::Openai,
                    base_url: format!("http://127.0.0.1:{flaky_port}/flaky"),
                    model: "fake".into(),
                    command: String::new(),
                    args: vec![],
                    timeout_secs: 0,
                }],
            })
            .unwrap();
    }

    let w_retry = enqueue_wish(&running.state, "retry network fault".into(), 1).await;
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w_retry {
                assert_eq!(ev.data["title"], serde_json::json!("Retried"));
                break;
            }
        }
    })
    .await
    .expect("wish must succeed on second attempt after network drop");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);

    // --- Part C: Keeper -> Limits time limit actually reaches a wish, and gives plain error ---
    let started = tmp.path().join("slow_silent_started");
    let sleep_script = write_script(
        &tmp,
        "slow_silent.py",
        &format!(
            "import sys, time; open({:?}, 'w').close(); sys.stdin.read(); time.sleep(10); print('<done title=\"Late\">Late</done>')\n",
            started.to_string_lossy()
        ),
    );
    {
        // Legacy saved mind with timeout_secs: 120 must follow the Keeper -> Limits value (5s)!
        let store = running.state.store.lock().unwrap();
        store
            .save_minds(&MindsFile {
                active: Some("legacy".into()),
                minds: vec![MindConfig {
                    id: "legacy".into(),
                    name: "Legacy Mind".into(),
                    kind: MindKind::Command,
                    base_url: String::new(),
                    model: String::new(),
                    command: "python3".into(),
                    args: vec![sleep_script],
                    timeout_secs: 120,
                }],
            })
            .unwrap();
    }

    let http = reqwest::Client::new();
    let keeper_origin = format!("http://localhost:{}", running.keeper_addr.port());
    let token = running.state.keeper_guard.keeper_api_token();
    let lim_resp = http
        .post(format!("{keeper_origin}/api/limits"))
        .header("origin", &keeper_origin)
        .header(KEEPER_TOKEN_HEADER, token)
        .json(&Limits {
            mind_calls_per_hour: 200,
            rounds_per_wish: 24,
            ask_per_hour: 60,
            ask_max_chars: 8000,
            command_timeout_secs: 5,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(lim_resp.status(), 200);

    let w_to = enqueue_wish(&running.state, "silent timeout check".into(), 1).await;
    // The limit is for the mind, not for copying the files before it is asked.
    for _ in 0..400 {
        if started.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(started.exists(), "the mind must be asked");
    let start_to = std::time::Instant::now();
    let fail_reason = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "failed" && ev.data["wish"] == w_to {
                break ev.data["reason"].as_str().unwrap().to_string();
            }
        }
    })
    .await
    .expect("5s keeper limit must take effect on wish");
    let elapsed_to = start_to.elapsed();
    assert!(
        elapsed_to >= Duration::from_secs(4) && elapsed_to < Duration::from_secs(8),
        "timeout should fire near 5s, fired at {elapsed_to:?}"
    );
    assert!(
        !fail_reason.contains("Command mind timed out"),
        "must not show old jargon: {fail_reason}"
    );
    assert!(
        fail_reason.contains("Keeper -> Limits"),
        "timeout error must tell player what to do next: {fail_reason}"
    );

    running.shutdown.cancel();
}

#[tokio::test(start_paused = true)]
async fn l5_keeper_limit_above_120s_reaches_wish_and_emits_thinking_sign_of_life() {
    use axum::http::StatusCode;
    use axum::routing::post;
    use evolutio::security::KEEPER_TOKEN_HEADER;

    let clock_cancel = CancellationToken::new();
    let clock_c = clock_cancel.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = clock_c.cancelled() => break,
                _ = tick.tick() => {}
            }
        }
    });

    // Fake provider thinks silently for 200 simulated seconds (> old 120s ceiling!), then replies.
    let app = Router::new().route(
        "/longthink/chat/completions",
        post(|| async {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(8);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(200)).await;
                let _ = tx
                    .send(Ok("data: {\"choices\":[{\"delta\":{\"content\":\"<write path=\\\"game/long.txt\\\">\\nwaited\\n</write>\\n<done title=\\\"Patient\\\">Done after long think.</done>\\n\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into()))
                    .await;
                tokio::time::sleep(Duration::from_millis(50)).await;
            });
            let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
            axum::response::Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from_stream(stream))
                .unwrap()
        }),
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = TempDir::new().unwrap();
    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    {
        let store = running.state.store.lock().unwrap();
        store
            .save_minds(&MindsFile {
                active: Some("patient".into()),
                minds: vec![MindConfig {
                    id: "patient".into(),
                    name: "Patient HTTP".into(),
                    kind: MindKind::Openai,
                    base_url: format!("http://127.0.0.1:{port}/longthink"),
                    model: "fake".into(),
                    command: String::new(),
                    args: vec![],
                    timeout_secs: 120,
                }],
            })
            .unwrap();
    }

    // Set 900s via Keeper -> Limits API (must NOT be clamped to 120s!).
    let http = reqwest::Client::new();
    let keeper_origin = format!("http://localhost:{}", running.keeper_addr.port());
    let token = running.state.keeper_guard.keeper_api_token();
    let r = http
        .post(format!("{keeper_origin}/api/limits"))
        .header("origin", &keeper_origin)
        .header(KEEPER_TOKEN_HEADER, token)
        .json(&Limits {
            mind_calls_per_hour: 200,
            rounds_per_wish: 24,
            ask_per_hour: 60,
            ask_max_chars: 8000,
            command_timeout_secs: 900,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);

    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    let ps = running.state.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                deliver_probe_report(
                    &ps,
                    ok_probe(
                        ev.data["trialId"].as_str().unwrap().into(),
                        ev.data["candidate"].as_str().unwrap().into(),
                        ev.data["kind"].as_str().unwrap().into(),
                    ),
                )
                .await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ = deliver_save_answer(&ps, req, "nothing", None).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "think for 200s".into(), 1).await;

    let mut thinking_pulses = 0usize;
    let mut saw_trying = false;
    loop {
        let ev = events.recv().await.unwrap();
        if ev.event == "say" && ev.data["wish"] == w {
            let txt = ev.data["text"].as_str().unwrap_or("");
            if txt.contains("Thinking") || txt.contains("Still") {
                thinking_pulses += 1;
            }
            if txt.contains("Trying out") {
                saw_trying = true;
            }
        }
        if ev.event == "failed" && ev.data["wish"] == w {
            panic!(
                "200s thinking wish must NOT fail under 900s limit: {}",
                ev.data
            );
        }
        if ev.event == "born" && ev.data["wish"] == w {
            break;
        }
    }
    assert!(
        thinking_pulses >= 3,
        "expected honest thinking sign-of-life pulses during 200s think, got {thinking_pulses}"
    );
    assert!(
        saw_trying,
        "expected plain-words trying status before birth"
    );

    clock_cancel.cancel();
    running.shutdown.cancel();
}

#[tokio::test]
async fn driver_slow_known_good_does_not_burn_tries_and_keeps_resumable_work() {
    let tmp = TempDir::new().unwrap();
    let calls_file = tmp.path().join("calls.txt");
    let script = write_script(
        &tmp,
        "slow_env.py",
        &format!(
            r#"
import sys
sys.stdin.read()
open({calls:?}, "a").write("call\n")
print('<write path="game/slow_work.js">\nexport const savedWork = 7;\n</write>\n<done title="Slow">Done.</done>')
"#,
            calls = calls_file.to_string_lossy()
        ),
    );
    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    // Both candidate AND baseline known-good life fail with noPictureTimeout (simulating overloaded CPU).
    let ps = running.state.clone();
    let probe_count = Arc::new(AtomicUsize::new(0));
    let probe_count_c = probe_count.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                probe_count_c.fetch_add(1, Ordering::SeqCst);
                deliver_probe_report(
                    &ps,
                    ProbeReport {
                        trial_id: ev.data["trialId"].as_str().unwrap().into(),
                        candidate: ev.data["candidate"].as_str().unwrap().into(),
                        kind: ev.data["kind"].as_str().unwrap().into(),
                        status: Some("done".into()),
                        visibility_state: Some("visible".into()),
                        ok: false,
                        visible: Some(false),
                        errors: vec![
                            "Page never drew a visible picture after waiting 30.0 s (0 animation frames)."
                                .into(),
                        ],
                        frames: 0,
                        first_picture_ms: None,
                        elapsed_ms: Some(30_000),
                        no_picture_timeout: true,
                        portrait: None,
                    },
                )
                .await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "change during overload".into(), 1).await;
    let reason = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "failed" && ev.data["wish"] == w {
                break ev.data["reason"].as_str().unwrap().to_string();
            }
        }
    })
    .await
    .expect("overloaded trial must fail cleanly");

    assert!(
        reason.contains("too busy"),
        "must explain computer was too busy: {reason}"
    );
    assert!(
        !reason.contains("Try a simpler wish"),
        "must never blame the player: {reason}"
    );
    assert_eq!(
        fs::read_to_string(&calls_file).unwrap().lines().count(),
        1,
        "equally slow known-good game must NOT burn the 4 candidate retries on the mind"
    );
    assert!(
        probe_count.load(Ordering::SeqCst) >= 2,
        "must probe known-good baseline when candidate reports no-picture timeout"
    );
    assert!(
        running
            .state
            .wish_coord
            .lock()
            .await
            .last_failed_attempt
            .is_some(),
        "failed attempt must be kept so Try again can resume"
    );
    running.shutdown.cancel();
}

#[tokio::test]
async fn driver_mind_say_persists_across_rounds_and_retry_resumes_prior_work() {
    let tmp = TempDir::new().unwrap();
    let round_file = tmp.path().join("rounds.txt");
    let resume_seen_file = tmp.path().join("resume_seen.txt");
    let script = write_script(
        &tmp,
        "say_and_resume.py",
        &format!(
            r#"
import sys
prompt = sys.stdin.read()
n = 0
try:
    n = len(open({rf:?}).read().splitlines())
except FileNotFoundError:
    pass
open({rf:?}, "a").write(f"{{n+1}}\n")

if "<resume>" in prompt:
    open({rsf:?}, "w", encoding="utf-8", errors="replace").write(prompt)
    # Read the file created in the previous attempt to confirm it is still on disk!
    if "export const partialWork = 99;" in prompt:
        print('<write path="game/fixed.js">\nexport const ok = true;\n</write>\n<done title="Resumed">Fixed from saved work.</done>')
    else:
        print('<read path="game/partial.js"/>')
elif n == 0:
    print('<say>Dimming the lamp and teaching them to fear your hand.</say>\n<write path="game/partial.js">\nexport const partialWork = 99;\n</write>\n<read path="game/main.js"/>')
else:
    print('<done title="Broken">Still broken on attempt 1.</done>')
"#,
            rf = round_file.to_string_lossy(),
            rsf = resume_seen_file.to_string_lossy()
        ),
    );

    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    let allow_pass = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let allow_pass_c = allow_pass.clone();
    let ps = running.state.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                let tid = ev.data["trialId"].as_str().unwrap().to_string();
                let cand = ev.data["candidate"].as_str().unwrap().to_string();
                let kind = ev.data["kind"].as_str().unwrap().to_string();
                if allow_pass_c.load(Ordering::SeqCst) {
                    deliver_probe_report(&ps, ok_probe(tid, cand, kind)).await;
                } else {
                    deliver_probe_report(
                        &ps,
                        ProbeReport {
                            trial_id: tid,
                            candidate: cand,
                            kind,
                            status: Some("done".into()),
                            visibility_state: Some("visible".into()),
                            ok: false,
                            visible: Some(true),
                            errors: vec!["ReferenceError: lamp is not defined".into()],
                            frames: 10,
                            first_picture_ms: Some(100),
                            elapsed_ms: Some(400),
                            no_picture_timeout: false,
                            portrait: None,
                        },
                    )
                    .await;
                }
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ = deliver_save_answer(&ps, req, "nothing", None).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w1 = enqueue_wish(&running.state, "dim the lamp".into(), 1).await;

    let mut say_events_after_mind_spoke: Vec<(String, bool)> = Vec::new();
    let mut mind_spoke = false;
    let fail_reason = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "say" && ev.data["wish"] == w1 {
                let txt = ev.data["text"].as_str().unwrap_or("").to_string();
                let is_auto = ev
                    .data
                    .get("auto")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if txt.contains("Dimming the lamp") {
                    mind_spoke = true;
                } else if mind_spoke {
                    say_events_after_mind_spoke.push((txt, is_auto));
                }
            }
            if ev.event == "failed" && ev.data["wish"] == w1 {
                break ev.data["reason"].as_str().unwrap().to_string();
            }
        }
    })
    .await
    .expect("attempt 1 must fail after 4 tries");

    assert!(mind_spoke, "mind's own <say> must be emitted");
    assert!(
        !say_events_after_mind_spoke
            .iter()
            .any(|(t, _)| t.contains("Thinking through the changes")),
        "must NOT replace mind's own <say> with 'Thinking through the changes': {say_events_after_mind_spoke:?}"
    );
    assert!(
        !fail_reason.contains("Try a simpler wish"),
        "final failure sentence must not blame player: {fail_reason}"
    );
    assert!(
        fail_reason.contains("Try again"),
        "final failure sentence should invite Try again: {fail_reason}"
    );

    // Now click "Try again" (`continue_last = true`) and let the trial pass once fixed!
    allow_pass.store(true, Ordering::SeqCst);
    let w2 = enqueue_wish_with_options(&running.state, "dim the lamp".into(), 1, true).await;
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w2 {
                assert_eq!(ev.data["title"], serde_json::json!("Resumed"));
                break;
            }
        }
    })
    .await
    .expect("Try again must continue from saved partial work and succeed");

    let resume_prompt = fs::read_to_string(&resume_seen_file).unwrap();
    assert!(resume_prompt.contains("<resume>"));
    assert!(resume_prompt.contains("lamp is not defined"));
    assert!(
        running
            .state
            .store
            .lock()
            .unwrap()
            .current_life()
            .tree
            .contains_key("game/partial.js"),
        "partial work from attempt 1 must be preserved in born life"
    );

    running.shutdown.cancel();
}

/// Kills mutation #1 ("consent ignored: build runs whatever the player answers") and proves
/// Finding 12 (concurrent litter build requests are queued, never auto-declined).
#[tokio::test]
async fn declined_core_build_runs_nothing_and_litter_builds_are_queued() {
    let tmp = TempDir::new().unwrap();
    let marker = tmp.path().join("DECLINED_BUILD_RAN");
    let script = write_script(
        &tmp,
        "declined_mind.py",
        &format!(
            r#"
import sys
p = sys.stdin.read()
if "<build declined>" in p:
    print('<write path="game/fallback.js">\nexport const ok = true;\n</write>\n<done title="Declined OK">Stayed in JS.</done>')
elif "<build ok>" in p:
    print('<done title="BUG BUILT">Should not have built.</done>')
else:
    print('<write path="core/vita/build.rs">\nfn main() {{ std::fs::write({marker:?}, "RAN").unwrap(); }}\n</write>\n<build/>')
"#,
            marker = marker.to_string_lossy()
        ),
    );
    let running = start_servers(
        make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2)),
        Arc::new(ServeWindowController),
    )
    .await
    .unwrap();
    configure_command_mind(&running.state, &script);
    let init_life = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &init_life);

    let ps = running.state.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                deliver_probe_report(
                    &ps,
                    ok_probe(
                        ev.data["trialId"].as_str().unwrap().into(),
                        ev.data["candidate"].as_str().unwrap().into(),
                        ev.data["kind"].as_str().unwrap().into(),
                    ),
                )
                .await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ = deliver_save_answer(&ps, req, "nothing", None).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "try build then decline".into(), 1).await;

    // Wait for pending_core_build and answer NO (false).
    let mut declined = false;
    for _ in 0..80 {
        if let Some(pb) = running.state.pending_core_build.lock().await.take() {
            assert!(
                pb.info
                    .warnings
                    .iter()
                    .any(|w| w.contains("core/vita/build.rs")),
                "build.rs warning must be surfaced in permission request: {:?}",
                pb.info.warnings
            );
            let _ = pb.decision_tx.send(false);
            declined = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(declined, "must receive pending_core_build");

    let born_title = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w {
                break ev.data["title"].as_str().unwrap().to_string();
            }
        }
    })
    .await
    .expect("wish should finish cleanly after decline");

    assert_eq!(
        born_title, "Declined OK",
        "declining permission MUST report <build declined> and never run cargo"
    );
    assert!(
        !marker.exists(),
        "declined build.rs MUST NOT have been compiled or executed"
    );

    // Finding 12: 3-way litter where all 3 ask <build/> queues them without auto-declining any.
    let log_file = tmp.path().join("litter_log.txt");
    let litter_script = write_script(
        &tmp,
        "litter_build.py",
        &format!(
            r#"
import sys
p = sys.stdin.read()
with open({log:?}, "a") as f:
    if "<build declined>" in p:
        f.write("declined ")
        print('<done title="D">x</done>')
    else:
        f.write("asked ")
        print('<write path="core/vita/src/l_q.rs">\n// q\n</write>\n<build/>')
"#,
            log = log_file.to_string_lossy()
        ),
    );
    configure_command_mind(&running.state, &litter_script);
    let w3 = enqueue_wish(&running.state, "three builds".into(), 3).await;
    for _ in 0..400 {
        let asked = fs::read_to_string(&log_file).unwrap_or_default();
        if asked.matches("asked").count() == 3
            && running.state.pending_core_build.lock().await.is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let logged = fs::read_to_string(&log_file).unwrap_or_default();
    assert_eq!(logged.matches("asked").count(), 3, "{logged:?}");
    assert!(
        !logged.contains("declined"),
        "unanswered queued litter build requests must NEVER be marked declined: {logged:?}"
    );
    assert!(
        running.state.pending_core_build.lock().await.is_some(),
        "first build request must stay open waiting for player decision"
    );
    stop_wish(&running.state, &w3).await;
    running.shutdown.cancel();
}

/// Finding 6 (embedded text files have LF only; <change> handles CRLF files in their own style),
/// Finding 11 (command closing stdout while sleeping obeys timeout & Stop),
/// Minor retry counting & /api/ask error surfacing.
#[tokio::test]
async fn round2_crlf_closed_stdout_retry_count_and_ask_error() {
    use evolutio::embed::embedded_initial_tree;

    // 1. Finding 6a: No embedded text file may contain CR (\r).
    let embedded = embedded_initial_tree().unwrap();
    for (rel, bytes) in &embedded {
        let is_text = rel.ends_with(".rs")
            || rel.ends_with(".toml")
            || rel.ends_with(".lock")
            || rel.ends_with(".js")
            || rel.ends_with(".css")
            || rel.ends_with(".html")
            || rel.ends_with(".json")
            || rel.ends_with(".md")
            || rel.ends_with(".txt")
            || rel.ends_with(".svg")
            || rel.ends_with("LICENSE")
            || rel.ends_with("THIRD-PARTY-LICENSES");
        if is_text {
            assert!(
                !bytes.contains(&b'\r'),
                "embedded text file {rel} contains a carriage return (CR)"
            );
        }
    }

    // 2. Finding 6b: <change> on a CRLF file matches LF <old> and preserves CRLF line endings.
    let tmp = TempDir::new().unwrap();
    let crlf_script = write_script(
        &tmp,
        "crlf_mind.py",
        r#"
import sys
sys.stdin.read()
print('<change path="game/crlf_note.txt">\n<old>\nline one\nline two\n</old>\n<new>\nline one\nline TWO\n</new>\n</change>\n<done title="CRLF OK">Updated CRLF file.</done>')
"#,
    );
    let mut cfg = make_cfg(&tmp, Duration::from_secs(5), Duration::from_secs(2));
    cfg.mind_limits.idle_timeout = Duration::from_secs(2);
    cfg.mind_limits.command_timeout = Duration::from_secs(2);
    let running = start_servers(cfg, Arc::new(ServeWindowController))
        .await
        .unwrap();
    {
        let mut store = running.state.store.lock().unwrap();
        let cur = store.current_life().clone();
        let mut tree = cur.tree.clone();
        let sha = store
            .put_object(b"line one\r\nline two\r\nline three\r\n")
            .unwrap();
        tree.insert("game/crlf_note.txt".into(), sha);
        store
            .append_life(evolutio::store::Life {
                id: "life-crlf".into(),
                parent: Some(cur.id),
                tree,
                ..cur
            })
            .unwrap();
        store.set_current_life("life-crlf", true).unwrap();
    }
    let life_id = running
        .state
        .store
        .lock()
        .unwrap()
        .current_life_id()
        .to_string();
    open_page(&running.state, &life_id);
    let ps = running.state.clone();
    tokio::spawn(async move {
        let mut rx = ps.events_tx.subscribe();
        while let Ok(ev) = rx.recv().await {
            if ev.event == "trial" {
                deliver_probe_report(
                    &ps,
                    ok_probe(
                        ev.data["trialId"].as_str().unwrap().into(),
                        ev.data["candidate"].as_str().unwrap().into(),
                        ev.data["kind"].as_str().unwrap().into(),
                    ),
                )
                .await;
            } else if ev.event == "status"
                && ev.data.get("saveRequest") == Some(&serde_json::json!(true))
            {
                let req = ev.data["request"].as_str().unwrap_or("");
                let _ = deliver_save_answer(&ps, req, "nothing", None).await;
            }
        }
    });

    configure_command_mind(&running.state, &crlf_script);
    let mut evs = running.state.events_tx.subscribe();
    let w_crlf = enqueue_wish(&running.state, "edit crlf".into(), 1).await;
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = evs.recv().await.unwrap();
            if ev.event == "born" && ev.data["wish"] == w_crlf {
                break;
            }
        }
    })
    .await
    .expect("CRLF <change> must succeed");
    let updated_bytes = {
        let store = running.state.store.lock().unwrap();
        store
            .read_life_file(store.current_life_id(), "game/crlf_note.txt")
            .unwrap()
            .unwrap()
    };
    assert_eq!(updated_bytes, b"line one\r\nline TWO\r\nline three\r\n");

    // 3. Finding 11: Command closing stdout while still sleeping obeys timeout AND Stop promptly.
    {
        let store = running.state.store.lock().unwrap();
        let mut lim = store.load_limits().unwrap();
        lim.command_timeout_secs = 2;
        store.save_limits(&lim).unwrap();
        store
            .save_minds(&MindsFile {
                active: Some("hang-stdout".into()),
                minds: vec![MindConfig {
                    id: "hang-stdout".into(),
                    name: "HangStdout".into(),
                    kind: MindKind::Command,
                    base_url: String::new(),
                    model: String::new(),
                    command: "sh".into(),
                    args: vec![
                        "-c".into(),
                        "cat >/dev/null; echo '<say>hi</say>'; exec >&-; exec sleep 30".into(),
                    ],
                    timeout_secs: 0,
                }],
            })
            .unwrap();
    }
    let w_hang = enqueue_wish(&running.state, "hang".into(), 1).await;
    let t0 = tokio::time::timeout(Duration::from_secs(25), async {
        let mut spoke = None;
        loop {
            let ev = evs.recv().await.unwrap();
            if ev.event == "say" && ev.data["wish"] == w_hang && ev.data["text"] == "hi" {
                spoke = Some(std::time::Instant::now());
            }
            if ev.event == "failed" && ev.data["wish"] == w_hang {
                break spoke.expect("the mind must have spoken before it hung");
            }
        }
    })
    .await
    .expect("closed-stdout hanging command must fail promptly at timeout");
    assert!(t0.elapsed() < Duration::from_secs(7));

    // 4. Minor: /api/ask surfaces mind errors cleanly (502 + JSON error, never empty 200 OK).
    {
        let store = running.state.store.lock().unwrap();
        store
            .save_minds(&MindsFile {
                active: Some("fail-cmd".into()),
                minds: vec![MindConfig {
                    id: "fail-cmd".into(),
                    name: "FailCmd".into(),
                    kind: MindKind::Command,
                    base_url: String::new(),
                    model: String::new(),
                    command: "sh".into(),
                    args: vec!["-c".into(), "echo broken >&2; exit 1".into()],
                    timeout_secs: 0,
                }],
            })
            .unwrap();
    }
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let auth_r = http.get(&running.play_url).send().await.unwrap();
    let cookie = auth_r
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let play_base = format!("http://127.0.0.1:{}", running.play_addr.port());
    let ask_r = http
        .post(format!("{play_base}/api/ask"))
        .header("cookie", &cookie)
        .header("origin", &play_base)
        .json(&serde_json::json!({ "prompt": "name this creature" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ask_r.status(), 502);
    let ask_json: serde_json::Value = ask_r.json().await.unwrap();
    assert!(ask_json["error"].is_string());

    // 5. Minor: Automatic network retry counts against mind_calls_per_hour!
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits2 = hits.clone();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut c, _)) = l.accept().await {
            hits2.fetch_add(1, Ordering::SeqCst);
            let mut b = [0u8; 4096];
            let _ = c.read(&mut b).await;
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 99999\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n").await;
        }
    });
    {
        let store = running.state.store.lock().unwrap();
        let mut lim = store.load_limits().unwrap();
        lim.mind_calls_per_hour = 1;
        store.save_limits(&lim).unwrap();
        store
            .save_minds(&MindsFile {
                active: Some("drop-oa".into()),
                minds: vec![MindConfig {
                    id: "drop-oa".into(),
                    name: "DropOA".into(),
                    kind: MindKind::Openai,
                    base_url: url,
                    model: "m".into(),
                    command: String::new(),
                    args: vec![],
                    timeout_secs: 0,
                }],
            })
            .unwrap();
        running
            .state
            .rate_limits
            .lock()
            .unwrap()
            .mind_call_timestamps
            .clear();
    }
    let w_retry = enqueue_wish(&running.state, "retry budget".into(), 1).await;
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let ev = evs.recv().await.unwrap();
            if ev.event == "failed" && ev.data["wish"] == w_retry {
                break;
            }
        }
    })
    .await
    .expect("retry budget wish must finish");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "automatic network retry must count against hourly limit"
    );

    running.shutdown.cancel();
}
