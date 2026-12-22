use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use evolutio::minds::{
    ChatMessage, MessageRole, MindRequest, discover_minds, list_models, stream_mind,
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
}

async fn start_fake_providers() -> (u16, Arc<Mutex<CapturedHeaders>>) {
    let captured = Arc::new(Mutex::new(CapturedHeaders::default()));
    let app = Router::new()
        // OpenAI-compatible
        .route(
            "/v1/models",
            get(|headers: HeaderMap| async move {
                let _ = headers;
                Json(serde_json::json!({
                    "data": [
                        {"id": "zebra-model"},
                        {"id": "alpha-model"}
                    ]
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
                    "data: {\"choices\":[{\"delta\":{\"content\":\"OpenAI\"}}]}\n\n",
                    "data: [DONE]\n\n"
                );
                (
                    StatusCode::OK,
                    [("content-type", "text/event-stream")],
                    sse,
                )
                    .into_response()
            }),
        )
        // Anthropic
        .route(
            "/anthropic/v1/models",
            get(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                let mut g = cap.lock().await;
                g.anthropic_key = headers
                    .get("x-api-key")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
                g.anthropic_version = headers
                    .get("anthropic-version")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
                Json(serde_json::json!({
                    "data": [{"id": "claude-fake-1"}]
                }))
            }),
        )
        .route(
            "/anthropic/v1/messages",
            post(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                let mut g = cap.lock().await;
                g.anthropic_key = headers
                    .get("x-api-key")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
                g.anthropic_version = headers
                    .get("anthropic-version")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
                let sse = concat!(
                    "event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
                    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello \"}}\n\n",
                    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Anthropic\"}}\n\n",
                    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
                );
                (
                    StatusCode::OK,
                    [("content-type", "text/event-stream")],
                    sse,
                )
                    .into_response()
            }),
        )
        // Gemini
        .route(
            "/gemini/v1beta/models",
            get(|State(cap): State<Arc<Mutex<CapturedHeaders>>>, headers: HeaderMap| async move {
                cap.lock().await.gemini_key = headers
                    .get("x-goog-api-key")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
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
                cap.lock().await.gemini_key = headers
                    .get("x-goog-api-key")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
                let sse = concat!(
                    "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hello \"}],\"role\":\"model\"}}]}\n\n",
                    "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Gemini\"}],\"role\":\"model\"}}]}\n\n"
                );
                (
                    StatusCode::OK,
                    [("content-type", "text/event-stream")],
                    sse,
                )
                    .into_response()
            }),
        )
        // Slow stream for cancellation test
        .route(
            "/slow/chat/completions",
            post(|| async {
                let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(4);
                tokio::spawn(async move {
                    let _ = tx
                        .send(Ok(
                            "data: {\"choices\":[{\"delta\":{\"content\":\"chunk1\"}}]}\n\n"
                                .to_string(),
                        ))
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

#[tokio::test]
async fn all_four_mind_kinds_stream_list_models_and_cancel() {
    let (port, captured) = start_fake_providers().await;
    let client = reqwest::Client::new();

    // 1. OpenAI-compatible
    let openai_base = format!("http://127.0.0.1:{port}/v1");
    let models = list_models(&client, MindKind::Openai, &openai_base, Some("fake-oa-key"))
        .await
        .unwrap();
    assert_eq!(models, vec!["alpha-model", "zebra-model"]);

    let openai_cfg = MindConfig {
        id: "m1".into(),
        name: "Fake OpenAI".into(),
        kind: MindKind::Openai,
        base_url: openai_base,
        model: "alpha-model".into(),
        command: String::new(),
        args: vec![],
        timeout_secs: 30,
    };
    let (tx, mut rx) = mpsc::channel(16);
    stream_mind(
        &client,
        &openai_cfg,
        Some("fake-oa-key"),
        &sample_req(),
        CancellationToken::new(),
        tx,
    )
    .await
    .unwrap();
    let mut text = String::new();
    while let Some(c) = rx.recv().await {
        text.push_str(&c);
    }
    assert_eq!(text, "Hello OpenAI");
    assert_eq!(
        captured.lock().await.auth.as_deref(),
        Some("Bearer fake-oa-key")
    );

    // 2. Anthropic
    let ant_base = format!("http://127.0.0.1:{port}/anthropic");
    let ant_models = list_models(
        &client,
        MindKind::Anthropic,
        &ant_base,
        Some("fake-ant-key"),
    )
    .await
    .unwrap();
    assert_eq!(ant_models, vec!["claude-fake-1"]);

    let ant_cfg = MindConfig {
        id: "m2".into(),
        name: "Fake Anthropic".into(),
        kind: MindKind::Anthropic,
        base_url: ant_base,
        model: "claude-fake-1".into(),
        command: String::new(),
        args: vec![],
        timeout_secs: 30,
    };
    let (tx, mut rx) = mpsc::channel(16);
    stream_mind(
        &client,
        &ant_cfg,
        Some("fake-ant-key"),
        &sample_req(),
        CancellationToken::new(),
        tx,
    )
    .await
    .unwrap();
    let mut text = String::new();
    while let Some(c) = rx.recv().await {
        text.push_str(&c);
    }
    assert_eq!(text, "Hello Anthropic");
    assert_eq!(
        captured.lock().await.anthropic_key.as_deref(),
        Some("fake-ant-key")
    );
    assert_eq!(
        captured.lock().await.anthropic_version.as_deref(),
        Some("2023-06-01")
    );

    // 3. Gemini
    let gem_base = format!("http://127.0.0.1:{port}/gemini");
    let gem_models = list_models(&client, MindKind::Gemini, &gem_base, Some("fake-gem-key"))
        .await
        .unwrap();
    assert_eq!(gem_models, vec!["gemini-fake-1"]);

    let gem_cfg = MindConfig {
        id: "m3".into(),
        name: "Fake Gemini".into(),
        kind: MindKind::Gemini,
        base_url: gem_base,
        model: "gemini-fake-1".into(),
        command: String::new(),
        args: vec![],
        timeout_secs: 30,
    };
    let (tx, mut rx) = mpsc::channel(16);
    stream_mind(
        &client,
        &gem_cfg,
        Some("fake-gem-key"),
        &sample_req(),
        CancellationToken::new(),
        tx,
    )
    .await
    .unwrap();
    let mut text = String::new();
    while let Some(c) = rx.recv().await {
        text.push_str(&c);
    }
    assert_eq!(text, "Hello Gemini");
    assert_eq!(
        captured.lock().await.gemini_key.as_deref(),
        Some("fake-gem-key")
    );

    // 4. Command mind: reads stdin, runs in an empty temp dir, streams stdout, cancellable.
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
    let (tx, mut rx) = mpsc::channel(16);
    stream_mind(
        &client,
        &cmd_cfg,
        None,
        &sample_req(),
        CancellationToken::new(),
        tx,
    )
    .await
    .unwrap();
    let mut out = String::new();
    while let Some(c) = rx.recv().await {
        out.push_str(&c);
    }
    assert!(
        out.contains("CWD_EMPTY=True"),
        "command must run in empty temp dir: {out}"
    );
    assert!(
        out.contains("GOT=True"),
        "command must receive prompt on stdin: {out}"
    );

    // 5. Cancellation of HTTP stream.
    let slow_cfg = MindConfig {
        id: "m5".into(),
        name: "Slow OpenAI".into(),
        kind: MindKind::Openai,
        base_url: format!("http://127.0.0.1:{port}/slow"),
        model: "slow".into(),
        command: String::new(),
        args: vec![],
        timeout_secs: 30,
    };
    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    let (tx, mut rx) = mpsc::channel(16);
    let task = tokio::spawn(async move {
        stream_mind(&client, &slow_cfg, None, &sample_req(), cancel, tx).await
    });
    let first = rx.recv().await.unwrap();
    assert_eq!(first, "chunk1");
    cancel_trigger.cancel();
    let res = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("cancel must stop promptly")
        .unwrap();
    assert!(res.is_err());

    // 6. Discovery returns strictly alphabetical list.
    let discovered = discover_minds(&reqwest::Client::new()).await;
    let labels: Vec<String> = discovered
        .iter()
        .map(|d| d.label.to_ascii_lowercase())
        .collect();
    let mut sorted = labels.clone();
    sorted.sort();
    assert_eq!(labels, sorted, "discovery must be strictly alphabetical");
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

    // Changing the base URL invalidates and clears the bound key.
    assert!(
        secrets
            .get_key("mind-1", "https://evil.example.test/v1")
            .is_none()
    );
    // Original URL also cleared after mismatch!
    assert!(
        secrets
            .get_key("mind-1", "https://api.example.test/v1")
            .is_none()
    );
}
