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
    ProbeReport, answer_wish, choose_litter, deliver_probe_report, enqueue_wish, stop_wish,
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
    fn open_play_url(&self, _url: String) -> bool {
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
    running.state.record_frame_alive(Some(&init_life));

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
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "edit something".into(), 1).await;

    tokio::time::timeout(Duration::from_secs(5), async {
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
    running.state.record_frame_alive(Some(&init_life));
    // Age heartbeat past 2.5s so stopped heartbeats register as stuck!
    running.state.frame_health.lock().unwrap().last_alive_ms -= 3000;

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "freeze".into(), 1).await;

    let fail_ev = tokio::time::timeout(Duration::from_secs(5), async {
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
    running.state.record_frame_alive(Some(&init_life));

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
                        portrait: None,
                    },
                )
                .await;
                tokio::time::sleep(Duration::from_millis(1100)).await;
                deliver_probe_report(&ps, ok_probe(tid, cand, kind)).await;
            }
        }
    });

    let mut events = running.state.events_tx.subscribe();
    let w = enqueue_wish(&running.state, "calm wish".into(), 1).await;

    tokio::time::timeout(Duration::from_secs(5), async {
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
        running.state.record_frame_alive(Some(&prev_life));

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
                }
            }
        });

        let mut events = running.state.events_tx.subscribe();
        let w = enqueue_wish(&running.state, "break frame".into(), 1).await;
        bad_life = tokio::time::timeout(Duration::from_secs(5), async {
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
    running.state.record_frame_alive(Some(&init_life));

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
    let life_for_save = init_life.clone();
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
                let _ = http
                    .put(format!("{base_c}/api/save?life={life_for_save}"))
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
    let new_life = tokio::time::timeout(Duration::from_secs(5), async {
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
    let lit_ev = tokio::time::timeout(Duration::from_secs(8), async {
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
    tokio::time::timeout(Duration::from_secs(5), async {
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
