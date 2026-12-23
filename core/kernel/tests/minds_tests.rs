use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use evolutio::minds::{
    ChatMessage, MessageRole, MindRequest, StreamLimits, StreamOutcome, build_mind_http_client,
    discover_minds, list_models, stream_mind, stream_mind_with_limits,
};
use evolutio::secrets::{SecretBackend, SecretStore};
use evolutio::store::{MindConfig, MindKind};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct CapturedHeaders {
    auth: Option<String>,
    anthropic_key: Option<String>,
    anthropic_version: Option<String>,
    gemini_key: Option<String>,
    redirect_reached: bool,
    redirect_leaked_key: bool,
}

async fn start_fake_providers() -> (u16, Arc<Mutex<CapturedHeaders>>) {
    let captured = Arc::new(Mutex::new(CapturedHeaders::default()));
    let app = Router::new()
        // OpenAI-compatible happy path
        .route(
            "/v1/models",
            get(|| async {
                Json(serde_json::json!({
                    "data": [{"id": "zebra-model"}, {"id": "alpha-model"}]
                }))
            }),
        )
        .route(
            "/v1/chat/completions",
            post(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                cap.lock().await.auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
                let sse = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"OpenAI\"},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                );
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        // B11 OpenAI failure shapes
        .route(
            "/err-openai-mid/chat/completions",
            post(|| async {
                let sse = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"<say>a</say>\\n\"}}]}\n\n",
                    "data: {\"error\":{\"message\":\"Insufficient credits\"}}\n\n"
                );
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-openai-len/chat/completions",
            post(|| async {
                let sse = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"<write\"},\"finish_reason\":\"length\"}]}\n\n",
                    "data: [DONE]\n\n"
                );
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-openai-cut/chat/completions",
            post(|| async {
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"abc\"}}]}\n\n";
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-openai-refusal/chat/completions",
            post(|| async {
                let sse = "data: {\"choices\":[{\"delta\":{\"refusal\":\"Cannot do that\"}}]}\n\ndata: [DONE]\n\n";
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/no-trailing-nl/chat/completions",
            post(|| async {
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"tail\"},\"finish_reason\":\"stop\"}]}";
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        // Anthropic happy + B11 failure shapes
        .route(
            "/anthropic/v1/models",
            get(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                let mut g = cap.lock().await;
                g.anthropic_key = headers.get("x-api-key").and_then(|v| v.to_str().ok()).map(String::from);
                g.anthropic_version = headers.get("anthropic-version").and_then(|v| v.to_str().ok()).map(String::from);
                Json(serde_json::json!({"data": [{"id": "claude-fake-1"}]}))
            }),
        )
        .route(
            "/anthropic/v1/messages",
            post(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                let mut g = cap.lock().await;
                g.anthropic_key = headers.get("x-api-key").and_then(|v| v.to_str().ok()).map(String::from);
                g.anthropic_version = headers.get("anthropic-version").and_then(|v| v.to_str().ok()).map(String::from);
                let sse = concat!(
                    "event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
                    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello \"}}\n\n",
                    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Anthropic\"}}\n\n",
                    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
                );
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-ant-max/v1/messages",
            post(|| async {
                let sse = concat!(
                    "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"ab\"}}\n\n",
                    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\"}}\n\n",
                    "data: {\"type\":\"message_stop\"}\n\n"
                );
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-ant-refusal/v1/messages",
            post(|| async {
                let sse = concat!(
                    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"}}\n\n",
                    "data: {\"type\":\"message_stop\"}\n\n"
                );
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        // Gemini happy + B11 failure shapes
        .route(
            "/gemini/v1beta/models",
            get(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                cap.lock().await.gemini_key = headers.get("x-goog-api-key").and_then(|v| v.to_str().ok()).map(String::from);
                Json(serde_json::json!({
                    "models": [
                        {"name": "models/gemini-fake-1", "supportedGenerationMethods": ["generateContent"]},
                        {"name": "models/embed-only", "supportedGenerationMethods": ["embedContent"]}
                    ]
                }))
            }),
        )
        .route(
            "/gemini/v1beta/models/{model_action}",
            post(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                cap.lock().await.gemini_key = headers.get("x-goog-api-key").and_then(|v| v.to_str().ok()).map(String::from);
                let sse = concat!(
                    "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hello \"}],\"role\":\"model\"}}]}\n\n",
                    "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Gemini\"}],\"role\":\"model\"},\"finishReason\":\"STOP\"}]}\n\n"
                );
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-gem-mid/v1beta/models/{model_action}",
            post(|| async {
                let sse = "data: {\"error\":{\"message\":\"Quota exceeded\"}}\n\n";
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-gem-block/v1beta/models/{model_action}",
            post(|| async {
                let sse = "data: {\"promptFeedback\":{\"blockReason\":\"SAFETY\"}}\n\n";
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        .route(
            "/err-gem-max/v1beta/models/{model_action}",
            post(|| async {
                let sse = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ab\"}]},\"finishReason\":\"MAX_TOKENS\"}]}\n\n";
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        )
        // Redirect trap (Should-fix #1: keys must NEVER follow 307 redirects!)
        .route(
            "/redir/v1/messages",
            post(|| async {
                (StatusCode::TEMPORARY_REDIRECT, [("location", "/trap")]).into_response()
            }),
        )
        .route(
            "/trap",
            post(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                let mut g = cap.lock().await;
                g.redirect_reached = true;
                g.redirect_leaked_key =
                    headers.contains_key("x-api-key") || headers.contains_key("x-goog-api-key");
                StatusCode::OK
            }),
        )
        // Silent/slow stream for cancellation & B12 idle timeout
        .route(
            "/slow/chat/completions",
            post(|| async {
                let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(4);
                tokio::spawn(async move {
                    let _ = tx
                        .send(Ok("data: {\"choices\":[{\"delta\":{\"content\":\"chunk1\"}}]}\n\n".to_string()))
                        .await;
                    tokio::time::sleep(Duration::from_secs(30)).await;
                });
                let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
                axum::response::Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from_stream(stream))
                    .unwrap()
            }),
        )
        .with_state(captured.clone());

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, captured)
}

fn sample_req() -> MindRequest {
    MindRequest {
        system: "Be concise.".to_string(),
        messages: vec![ChatMessage {
            role: MessageRole::User,
            content: "Greet me.".to_string(),
        }],
    }
}

fn cfg(kind: MindKind, base: String, model: &str) -> MindConfig {
    MindConfig {
        id: "m".into(),
        name: "Test".into(),
        kind,
        base_url: base,
        model: model.into(),
        command: String::new(),
        args: vec![],
        timeout_secs: 30,
    }
}

async fn collect_stream(
    client: &reqwest::Client,
    c: &MindConfig,
    key: Option<&str>,
    limits: StreamLimits,
) -> (Result<StreamOutcome, String>, String) {
    let (tx, mut rx) = mpsc::channel(32);
    let res = stream_mind_with_limits(
        client,
        c,
        key,
        &sample_req(),
        limits,
        CancellationToken::new(),
        tx,
    )
    .await;
    let mut out = String::new();
    while let Some(s) = rx.recv().await {
        out.push_str(&s);
    }
    (res, out)
}

#[tokio::test]
async fn all_four_mind_kinds_stream_list_models_and_cancel() {
    let (port, captured) = start_fake_providers().await;
    let client = build_mind_http_client().unwrap();

    // 1. OpenAI
    let oa_base = format!("http://127.0.0.1:{port}/v1");
    assert_eq!(
        list_models(&client, MindKind::Openai, &oa_base, Some("fake-oa-key"))
            .await
            .unwrap(),
        vec!["alpha-model", "zebra-model"]
    );
    let (res, text) = collect_stream(
        &client,
        &cfg(MindKind::Openai, oa_base, "alpha-model"),
        Some("fake-oa-key"),
        StreamLimits::default(),
    )
    .await;
    assert_eq!(res.unwrap(), StreamOutcome::Complete);
    assert_eq!(text, "Hello OpenAI");
    assert_eq!(
        captured.lock().await.auth.as_deref(),
        Some("Bearer fake-oa-key")
    );

    // 2. Anthropic
    let ant_base = format!("http://127.0.0.1:{port}/anthropic");
    assert_eq!(
        list_models(
            &client,
            MindKind::Anthropic,
            &ant_base,
            Some("fake-ant-key")
        )
        .await
        .unwrap(),
        vec!["claude-fake-1"]
    );
    let (res, text) = collect_stream(
        &client,
        &cfg(MindKind::Anthropic, ant_base, "claude-fake-1"),
        Some("fake-ant-key"),
        StreamLimits::default(),
    )
    .await;
    assert_eq!(res.unwrap(), StreamOutcome::Complete);
    assert_eq!(text, "Hello Anthropic");

    // 3. Gemini
    let gem_base = format!("http://127.0.0.1:{port}/gemini");
    assert_eq!(
        list_models(&client, MindKind::Gemini, &gem_base, Some("fake-gem-key"))
            .await
            .unwrap(),
        vec!["gemini-fake-1"]
    );
    let (res, text) = collect_stream(
        &client,
        &cfg(MindKind::Gemini, gem_base, "gemini-fake-1"),
        Some("fake-gem-key"),
        StreamLimits::default(),
    )
    .await;
    assert_eq!(res.unwrap(), StreamOutcome::Complete);
    assert_eq!(text, "Hello Gemini");

    // 4. Command mind: empty temp dir + stdin + streaming stdout.
    let cmd_cfg = MindConfig {
        id: "m4".into(),
        name: "Scripted Command".into(),
        kind: MindKind::Command,
        base_url: String::new(),
        model: String::new(),
        command: "python3".into(),
        args: vec![
            "-c".into(),
            "import os, sys; data = sys.stdin.read(); print('CWD_EMPTY=' + str(len(os.listdir('.')) == 0)); print('GOT=' + str('Greet me.' in data))".into(),
        ],
        timeout_secs: 15,
    };
    let (res, out) = collect_stream(&client, &cmd_cfg, None, StreamLimits::default()).await;
    assert_eq!(res.unwrap(), StreamOutcome::Complete);
    assert!(out.contains("CWD_EMPTY=True"));
    assert!(out.contains("GOT=True"));

    // 5. Cancellation of HTTP stream.
    let slow_cfg = cfg(
        MindKind::Openai,
        format!("http://127.0.0.1:{port}/slow"),
        "slow",
    );
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let (tx, mut rx) = mpsc::channel(16);
    let c_clone = client.clone();
    let task = tokio::spawn(async move {
        stream_mind(&c_clone, &slow_cfg, None, &sample_req(), cancel, tx).await
    });
    assert_eq!(rx.recv().await.unwrap(), "chunk1");
    trigger.cancel();
    assert!(
        tokio::time::timeout(Duration::from_secs(15), task)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );

    // 6. B10 Discovery: strictly alphabetical, no unsafe codex/gemini/agy presets, claude has exact full args.
    let discovered = discover_minds(&client).await;
    let labels: Vec<String> = discovered
        .iter()
        .map(|d| d.label.to_ascii_lowercase())
        .collect();
    let mut sorted = labels.clone();
    sorted.sort();
    assert_eq!(labels, sorted);
    for item in &discovered {
        if item.kind == MindKind::Command {
            assert!(
                item.label.contains("Claude"),
                "only proven-safe CLI preset may be offered, got: {}",
                item.label
            );
            assert!(item.args.contains(&"--strict-mcp-config".to_string()));
            assert!(item.args.contains(&"".to_string()));
        }
    }
}

#[tokio::test]
async fn provider_errors_blocks_refusals_truncation_redirects_idle_and_size_caps() {
    let (port, captured) = start_fake_providers().await;
    let client = build_mind_http_client().unwrap();
    let lim = StreamLimits::default();

    // B11: OpenAI mid-stream error -> Err with clear message.
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Openai,
            format!("http://127.0.0.1:{port}/err-openai-mid"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(r.unwrap_err().contains("Insufficient credits"));

    // B11: OpenAI finish_reason=length -> Truncated.
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Openai,
            format!("http://127.0.0.1:{port}/err-openai-len"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(matches!(r.unwrap(), StreamOutcome::Truncated(_)));

    // B11: OpenAI cut without [DONE] -> Err.
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Openai,
            format!("http://127.0.0.1:{port}/err-openai-cut"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(r.is_err());

    // B11: OpenAI refusal -> Err.
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Openai,
            format!("http://127.0.0.1:{port}/err-openai-refusal"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(r.is_err());

    // B11: Last SSE event with no trailing newline still parsed.
    let (r, text) = collect_stream(
        &client,
        &cfg(
            MindKind::Openai,
            format!("http://127.0.0.1:{port}/no-trailing-nl"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert_eq!(r.unwrap(), StreamOutcome::Complete);
    assert_eq!(text, "tail");

    // B11: Anthropic max_tokens -> Truncated; refusal -> Err.
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Anthropic,
            format!("http://127.0.0.1:{port}/err-ant-max"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(matches!(r.unwrap(), StreamOutcome::Truncated(_)));
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Anthropic,
            format!("http://127.0.0.1:{port}/err-ant-refusal"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(r.is_err());

    // B11: Gemini mid-stream error, prompt block, MAX_TOKENS.
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Gemini,
            format!("http://127.0.0.1:{port}/err-gem-mid"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(r.unwrap_err().contains("Quota exceeded"));
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Gemini,
            format!("http://127.0.0.1:{port}/err-gem-block"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(r.unwrap_err().contains("SAFETY"));
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Gemini,
            format!("http://127.0.0.1:{port}/err-gem-max"),
            "m",
        ),
        None,
        lim,
    )
    .await;
    assert!(matches!(r.unwrap(), StreamOutcome::Truncated(_)));

    // Should-fix #1: 307 redirect is NOT followed and key is NEVER forwarded!
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Anthropic,
            format!("http://127.0.0.1:{port}/redir"),
            "m",
        ),
        Some("FAKE_SECRET_KEY"),
        lim,
    )
    .await;
    assert!(r.is_err());
    assert!(
        !captured.lock().await.redirect_reached,
        "mind client must not follow redirects"
    );
    assert!(!captured.lock().await.redirect_leaked_key);

    // B12: Idle timeout aborts silent HTTP server promptly with a player-friendly sentence.
    let short_idle = StreamLimits {
        idle_timeout: Duration::from_millis(300),
        max_reply_bytes: 1024 * 1024,
        command_timeout: Duration::from_secs(5),
    };
    let (r, _) = collect_stream(
        &client,
        &cfg(
            MindKind::Openai,
            format!("http://127.0.0.1:{port}/slow"),
            "m",
        ),
        None,
        short_idle,
    )
    .await;
    let idle_err = r.unwrap_err();
    assert!(
        idle_err.contains("stopped responding") && idle_err.contains("Keeper -> Limits"),
        "unexpected idle error: {idle_err}"
    );

    // B12: Runaway command mind is killed at max_reply_bytes cap!
    let runaway_cfg = MindConfig {
        id: "runaway".into(),
        name: "Runaway".into(),
        kind: MindKind::Command,
        base_url: String::new(),
        model: String::new(),
        command: "python3".into(),
        args: vec![
            "-c".into(),
            "import sys; sys.stdin.read(); print('A' * 100000)".into(),
        ],
        timeout_secs: 10,
    };
    let tiny_cap = StreamLimits {
        idle_timeout: Duration::from_secs(5),
        max_reply_bytes: 8 * 1024,
        command_timeout: Duration::from_secs(5),
    };
    let (r, _) = collect_stream(&client, &runaway_cfg, None, tiny_cap).await;
    assert!(r.unwrap_err().contains("size limit"));
}

#[test]
fn secrets_file_fallback_permissions_and_url_binding() {
    let tmp = TempDir::new().unwrap();
    let secrets = SecretStore::new(tmp.path().to_path_buf(), false);
    assert_eq!(secrets.backend(), SecretBackend::File);

    secrets
        .set_key(
            "mind-1",
            "https://api.example.test/v1",
            "FAKE_TEST_KEY_12345",
        )
        .unwrap();
    assert_eq!(
        secrets
            .get_key("mind-1", "https://api.example.test/v1")
            .as_deref(),
        Some("FAKE_TEST_KEY_12345")
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(tmp.path().join("secrets.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "secrets.json must be mode 0600");
    }

    assert!(
        secrets
            .get_key("mind-1", "https://evil.example.test/v1")
            .is_none()
    );
    assert!(
        secrets
            .get_key("mind-1", "https://api.example.test/v1")
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn long_thinking_http_streams_and_cache_markers_succeed_past_old_limits() {
    use evolutio::minds::{MindEvent, stream_mind_events};

    // Keeps the paused clock advancing in crisp 1-second virtual steps so loopback TCP epoll
    // never races a single 600-second jump while packets are in flight.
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

    let captured_ant_body = Arc::new(Mutex::new(serde_json::Value::Null));
    let cap_clone = captured_ant_body.clone();

    let app = Router::new()
        // Anthropic: 12 simulated minutes of pings + thinking_delta, then trickled text.
        .route(
            "/think-ant/v1/messages",
            post(move |Json(body): Json<serde_json::Value>| {
                let cap = cap_clone.clone();
                async move {
                    *cap.lock().await = body;
                    let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(16);
                    tokio::spawn(async move {
                        let _ = tx.send(Ok("data: {\"type\":\"message_start\"}\n\n".into())).await;
                        for _ in 0..24 {
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            let _ = tx
                                .send(Ok("data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"pondering\"}}\n\n".into()))
                                .await;
                        }
                        let _ = tx
                            .send(Ok("data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Thought \"}}\n\n".into()))
                            .await;
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let _ = tx
                            .send(Ok("data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"done.\"}}\n\n".into()))
                            .await;
                        let _ = tx.send(Ok("data: {\"type\":\"message_stop\"}\n\n".into())).await;
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    });
                    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
                    axum::response::Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "text/event-stream")
                        .body(axum::body::Body::from_stream(stream))
                        .unwrap()
                }
            }),
        )
        // OpenAI: 12 simulated minutes of SSE keep-alive comments + reasoning_content, then text.
        .route(
            "/think-oa/chat/completions",
            post(|| async {
                let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(16);
                tokio::spawn(async move {
                    for i in 0..24 {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        if i % 2 == 0 {
                            let _ = tx.send(Ok(": keep-alive\n\n".into())).await;
                        } else {
                            let _ = tx
                                .send(Ok("data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hmm\"}}]}\n\n".into()))
                                .await;
                        }
                    }
                    let _ = tx
                        .send(Ok("data: {\"choices\":[{\"delta\":{\"content\":\"OpenAI ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into()))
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
        )
        // Gemini: 12 simulated minutes of thought=true parts (which must NEVER leak into reply text), then real text.
        .route(
            "/think-gem/v1beta/models/{model_action}",
            post(|| async {
                let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(16);
                tokio::spawn(async move {
                    for _ in 0..24 {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        let _ = tx
                            .send(Ok("data: {\"candidates\":[{\"content\":{\"parts\":[{\"thought\":true,\"text\":\"<remove path=\\\"game/main.js\\\"/>\"}]}}]}\n\n".into()))
                            .await;
                    }
                    let _ = tx
                        .send(Ok("data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Gemini ok\"}]},\"finishReason\":\"STOP\"}]}\n\n".into()))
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
        )
        // Silent pre-header thinking for 5 simulated minutes (300s < 600s default).
        .route(
            "/preheader-think/chat/completions",
            post(|| async {
                tokio::time::sleep(Duration::from_secs(300)).await;
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"After 5m\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
            }),
        );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = build_mind_http_client().unwrap();
    let limits = StreamLimits::default();
    assert!(
        limits.idle_timeout >= Duration::from_secs(600),
        "default timeout must allow at least 10 minutes"
    );

    // 1. Anthropic long thinking + ephemeral cache markers on system and last user message.
    let (tx, mut rx) = mpsc::channel(64);
    let ant_cfg = cfg(
        MindKind::Anthropic,
        format!("http://127.0.0.1:{port}/think-ant"),
        "claude-test",
    );
    let c_clone = client.clone();
    let req = sample_req();
    let task = tokio::spawn(async move {
        stream_mind_events(
            &c_clone,
            &ant_cfg,
            Some("fake"),
            &req,
            limits,
            CancellationToken::new(),
            tx,
        )
        .await
    });
    let mut text = String::new();
    let mut thinking_count = 0usize;
    while let Some(ev) = rx.recv().await {
        match ev {
            MindEvent::Text(s) => text.push_str(&s),
            MindEvent::Thinking => thinking_count += 1,
        }
    }
    assert_eq!(task.await.unwrap().unwrap(), StreamOutcome::Complete);
    assert_eq!(text, "Thought done.");
    assert!(
        thinking_count >= 10,
        "expected thinking events, got {thinking_count}"
    );

    let sent_body = captured_ant_body.lock().await.clone();
    assert_eq!(
        sent_body["system"][0]["cache_control"]["type"],
        serde_json::json!("ephemeral"),
        "Anthropic system block must carry ephemeral cache_control"
    );
    assert_eq!(
        sent_body["messages"][0]["content"][0]["cache_control"]["type"],
        serde_json::json!("ephemeral"),
        "Anthropic last user message must carry ephemeral cache_control"
    );

    // 2. OpenAI long thinking with keep-alive comments + reasoning_content.
    let (tx, mut rx) = mpsc::channel(64);
    let oa_cfg = cfg(
        MindKind::Openai,
        format!("http://127.0.0.1:{port}/think-oa"),
        "o-test",
    );
    let c_clone = client.clone();
    let req = sample_req();
    let task = tokio::spawn(async move {
        stream_mind_events(
            &c_clone,
            &oa_cfg,
            None,
            &req,
            limits,
            CancellationToken::new(),
            tx,
        )
        .await
    });
    let mut oa_text = String::new();
    let mut oa_thinking = 0usize;
    while let Some(ev) = rx.recv().await {
        match ev {
            MindEvent::Text(s) => oa_text.push_str(&s),
            MindEvent::Thinking => oa_thinking += 1,
        }
    }
    assert_eq!(task.await.unwrap().unwrap(), StreamOutcome::Complete);
    assert_eq!(oa_text, "OpenAI ok");
    assert!(oa_thinking >= 10);

    // 3. Gemini long thinking: thought=true parts must NOT leak into reply text.
    let (tx, mut rx) = mpsc::channel(64);
    let gem_cfg = cfg(
        MindKind::Gemini,
        format!("http://127.0.0.1:{port}/think-gem"),
        "gem-test",
    );
    let c_clone = client.clone();
    let req = sample_req();
    let task = tokio::spawn(async move {
        stream_mind_events(
            &c_clone,
            &gem_cfg,
            None,
            &req,
            limits,
            CancellationToken::new(),
            tx,
        )
        .await
    });
    let mut gem_text = String::new();
    let mut gem_thinking = 0usize;
    while let Some(ev) = rx.recv().await {
        match ev {
            MindEvent::Text(s) => gem_text.push_str(&s),
            MindEvent::Thinking => gem_thinking += 1,
        }
    }
    assert_eq!(task.await.unwrap().unwrap(), StreamOutcome::Complete);
    assert_eq!(gem_text, "Gemini ok");
    assert!(!gem_text.contains("remove"), "thought parts must not leak");
    assert!(gem_thinking >= 10);

    // 4. 5 minutes of silent pre-header thinking succeeds cleanly.
    let pre_cfg = cfg(
        MindKind::Openai,
        format!("http://127.0.0.1:{port}/preheader-think"),
        "m",
    );
    let (r, pre_text) = collect_stream(&client, &pre_cfg, None, limits).await;
    assert_eq!(r.unwrap(), StreamOutcome::Complete);
    assert_eq!(pre_text, "After 5m");
    clock_cancel.cancel();
}

#[tokio::test]
async fn stream_json_command_streams_first_text_before_exit_and_ignores_legacy_120_cap() {
    use evolutio::minds::{MindEvent, stream_mind_events};

    let tmp = TempDir::new().unwrap();
    let script = tmp.path().join("fake_claude.py");
    std::fs::write(
        &script,
        r#"
import json, sys, time
sys.stdin.read()
def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
emit({"type": "system", "model": "fake-claude"})
emit({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": "step 1"}}})
time.sleep(0.1)
emit({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "<say>First sentence</say>\n"}}})
time.sleep(0.35)
emit({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "<done title=\"Streamed\">Done.</done>\n"}}})
emit({"type": "result", "is_error": False, "stop_reason": "end_turn"})
"#,
    )
    .unwrap();

    // Legacy saved mind with timeout_secs: 1 (if honoured, it would fail; it MUST be ignored!).
    let cmd_cfg = MindConfig {
        id: "claude-stream".into(),
        name: "Fake Claude".into(),
        kind: MindKind::Command,
        base_url: String::new(),
        model: String::new(),
        command: "python3".into(),
        args: vec![
            script.to_string_lossy().into_owned(),
            "--output-format".into(),
            "stream-json".into(),
            "--include-partial-messages".into(),
        ],
        timeout_secs: 1,
    };

    let client = build_mind_http_client().unwrap();
    let (tx, mut rx) = mpsc::channel(32);
    let start = std::time::Instant::now();
    let req = sample_req();
    let task = tokio::spawn(async move {
        stream_mind_events(
            &client,
            &cmd_cfg,
            None,
            &req,
            StreamLimits::default(),
            CancellationToken::new(),
            tx,
        )
        .await
    });

    let mut saw_thinking = false;
    let mut first_text_ms = None;
    let mut full_text = String::new();
    while let Some(ev) = rx.recv().await {
        match ev {
            MindEvent::Thinking => saw_thinking = true,
            MindEvent::Text(s) => {
                if first_text_ms.is_none() {
                    first_text_ms = Some(start.elapsed().as_millis());
                }
                full_text.push_str(&s);
            }
        }
    }
    let total_ms = start.elapsed().as_millis();
    assert_eq!(task.await.unwrap().unwrap(), StreamOutcome::Complete);
    assert!(
        saw_thinking,
        "must emit Thinking events during thinking_delta"
    );
    assert!(
        first_text_ms.unwrap() + 150 < total_ms,
        "first text ({first_text_ms:?}ms) must stream BEFORE process exits ({total_ms}ms)"
    );
    assert!(full_text.contains("<say>First sentence</say>"));
    assert!(full_text.contains("<done title=\"Streamed\">Done.</done>"));
}

#[tokio::test]
async fn endless_thinking_only_stream_hits_overall_cap() {
    use evolutio::minds::stream_mind_events;

    let app = Router::new().route(
        "/endless/chat/completions",
        post(|| async {
            let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(16);
            tokio::spawn(async move {
                for _ in 0..200 {
                    if tx
                        .send(Ok(
                            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"loop\"}}]}\n\n"
                                .into(),
                        ))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
            });
            axum::response::Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from_stream(
                    tokio_stream::wrappers::ReceiverStream::new(rx),
                ))
                .unwrap()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = MindConfig {
        id: "loop-oa".into(),
        name: "Loop".into(),
        kind: MindKind::Openai,
        base_url: format!("http://{addr}/endless"),
        model: "m".into(),
        command: String::new(),
        args: vec![],
        timeout_secs: 0,
    };
    let client = build_mind_http_client().unwrap();
    let (tx, _rx) = mpsc::channel(32);
    let lim = StreamLimits {
        idle_timeout: Duration::from_millis(300),
        command_timeout: Duration::from_millis(300),
        max_reply_bytes: 1024 * 1024,
    };
    let err = stream_mind_events(
        &client,
        &cfg,
        None,
        &sample_req(),
        lim,
        CancellationToken::new(),
        tx,
    )
    .await
    .unwrap_err();
    assert!(
        err.message.contains("too long thinking"),
        "expected overall thinking cap error, got: {}",
        err.message
    );

    // Minor E: When a reply IS already being written and hits the overall limit,
    // the message must NOT say "thinking".
    let app_writing = Router::new().route(
        "/endless-text/chat/completions",
        post(|| async {
            let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(16);
            tokio::spawn(async move {
                for _ in 0..200 {
                    if tx
                        .send(Ok(
                            "data: {\"choices\":[{\"delta\":{\"content\":\"still writing \"}}]}\n\n"
                                .into(),
                        ))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
            });
            axum::response::Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from_stream(
                    tokio_stream::wrappers::ReceiverStream::new(rx),
                ))
                .unwrap()
        }),
    );
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let srv2 = tokio::spawn(async move {
        let _ = axum::serve(listener2, app_writing).await;
    });
    let cfg_writing = MindConfig {
        id: "loop-writing".into(),
        name: "LoopWriting".into(),
        kind: MindKind::Openai,
        base_url: format!("http://{addr2}/endless-text"),
        model: "m".into(),
        command: String::new(),
        args: vec![],
        timeout_secs: 0,
    };
    let (tx2, _rx2) = mpsc::channel(32);
    let err2 = stream_mind_events(
        &client,
        &cfg_writing,
        None,
        &sample_req(),
        lim,
        CancellationToken::new(),
        tx2,
    )
    .await
    .unwrap_err();
    assert!(
        !err2.message.contains("thinking"),
        "overall limit while writing reply must not say 'thinking': {}",
        err2.message
    );
    assert!(
        err2.message.contains("too long to finish its reply"),
        "expected reply timeout message, got: {}",
        err2.message
    );

    srv.abort();
    srv2.abort();
}

/// Another copy of Evolutio tidies the temporary folder when it opens. It must leave alone the
/// working folder of an AI tool that is running.
#[tokio::test]
async fn working_folder_of_a_running_command_mind_survives_a_clean_up() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (at, go) = (tmp.path().join("at"), tmp.path().join("go"));
    let script = "import os, sys, time\nsys.stdin.read()\nopen(sys.argv[1] + '.new', 'w').write(os.getcwd())\nos.rename(sys.argv[1] + '.new', sys.argv[1])\nend = time.time() + 20\nwhile not os.path.exists(sys.argv[2]) and time.time() < end: time.sleep(0.02)\nprint('done')";
    let mut c = cfg(MindKind::Command, String::new(), "");
    c.command = "python3".into();
    c.args = vec![
        "-c".into(),
        script.into(),
        at.to_string_lossy().into_owned(),
        go.to_string_lossy().into_owned(),
    ];
    let running = tokio::spawn(async move {
        collect_stream(&reqwest::Client::new(), &c, None, StreamLimits::default()).await
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !at.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let folder = std::path::PathBuf::from(std::fs::read_to_string(&at).unwrap());
    evolutio::core_rebuild::cleanup_stale_startup_dirs(tmp.path());
    let survived = folder.is_dir();
    std::fs::write(&go, b"").unwrap();
    let (res, out) = running.await.unwrap();
    assert_eq!(res.unwrap(), StreamOutcome::Complete);
    assert!(out.contains("done"));
    assert!(survived, "the folder of a running tool was deleted");
    assert!(!folder.exists(), "and it goes when the tool has ended");
}
