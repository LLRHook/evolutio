use axum::http::{HeaderValue, header};
use axum::response::{Html, IntoResponse, Response};

const KEEPER_CSS: &str = include_str!("../../assets/keeper/keeper.css");
const KEEPER_JS: &str = include_str!("../../assets/keeper/keeper.js");
const FONT_WOFF2: &[u8] = include_bytes!("../../assets/fonts/FamiljenGrotesk.woff2");
const FONT_LICENSE: &str = include_str!("../../assets/fonts/OFL.txt");

pub async fn serve_css() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/css; charset=utf-8"),
        )],
        KEEPER_CSS,
    )
        .into_response()
}

pub async fn serve_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        )],
        KEEPER_JS,
    )
        .into_response()
}

pub async fn serve_font() -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static("font/woff2"))],
        FONT_WOFF2,
    )
        .into_response()
}

pub async fn serve_font_license() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        FONT_LICENSE,
    )
        .into_response()
}

fn render_shell(active_page: &str, title: &str, body_html: &str) -> Html<String> {
    let nav_item = |slug: &str, label: &str| {
        if slug == active_page {
            format!(r#"<a href="/{slug}" aria-current="page">{label}</a>"#)
        } else {
            format!(r#"<a href="/{slug}">{label}</a>"#)
        }
    };
    let nav = format!(
        "{}{}{}",
        nav_item("minds", "Minds"),
        nav_item("limits", "Limits"),
        nav_item("recovery", "Recovery"),
    );
    Html(format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title} — Evolutio</title>
  <link rel="stylesheet" href="/keeper.css">
</head>
<body data-page="{active_page}">
  <main class="wrap">
    <nav class="topbar" aria-label="Keeper sections">
      <div class="nav-links">{nav}</div>
      <button type="button" id="done-btn" class="primary">Done</button>
    </nav>
    <p id="status-line" class="status-line" role="status" aria-live="polite"></p>
    {body_html}
    <footer class="colophon">
      Typeface: Familjen Grotesk (<a href="/fonts/OFL.txt">SIL Open Font Licence</a>).
    </footer>
  </main>
  <script src="/keeper.js"></script>
</body>
</html>"#
    ))
}

pub async fn page_minds() -> Html<String> {
    render_shell(
        "minds",
        "Minds",
        r#"<h1>Choose a mind</h1>
<p class="lead">A mind is the AI helper that turns your wishes into changes in the game. Without one, the first cell still lives and evolves on its own.</p>
<p id="secret-backend-note" class="note"></p>

<h2>Connected minds</h2>
<ul id="minds-list" class="list"></ul>

<h2>Found on this computer</h2>
<p class="note">Local AI servers, locked-down assistant presets, and keys already set in your environment appear here in alphabetical order.</p>
<p><button type="button" id="discover-btn">Look again</button></p>
<ul id="discovered-list" class="list"></ul>

<h2>Connect another mind</h2>
<p class="note">First choose what kind of mind you want to connect.</p>
<div class="step-choices" role="group" aria-label="Mind kind">
  <button type="button" data-kind-choice="anthropic" aria-pressed="false">Anthropic</button>
  <button type="button" data-kind-choice="command" aria-pressed="false">Command on this computer</button>
  <button type="button" data-kind-choice="gemini" aria-pressed="false">Gemini</button>
  <button type="button" data-kind-choice="openai" aria-pressed="false">OpenAI-compatible server</button>
</div>

<form id="add-mind-form" class="stack">
  <input type="hidden" id="mind-kind" value="">
  <div id="add-mind-fields" class="stack hidden">
    <div class="field">
      <label for="mind-name">Name</label>
      <span class="hint">Any label you will recognise later.</span>
      <input type="text" id="mind-name" required>
    </div>

    <div class="field" id="field-url">
      <label for="mind-url">Server address</label>
      <span class="hint">Leave the suggested address for hosted services, or enter a local server address. Changing this later clears the saved key.</span>
      <input type="url" id="mind-url">
    </div>

    <div class="field" id="field-key">
      <label for="mind-key">Access key</label>
      <span class="hint">The secret password your provider gave you. Leave blank for local servers that do not need one.</span>
      <input type="password" id="mind-key" autocomplete="off">
    </div>

    <div class="field" id="field-model">
      <label for="mind-model">Model</label>
      <span class="hint">Ask the server for its models, or type a model name.</span>
      <input type="text" id="mind-model" list="model-options">
      <datalist id="model-options"></datalist>
      <div><button type="button" id="load-models-btn">Load models</button></div>
    </div>

    <div class="field hidden" id="field-command">
      <label for="mind-command">Program path or name</label>
      <span class="hint">A program you add here runs on your computer and may be able to act on the computer unless you pass flags that turn its tools off.</span>
      <input type="text" id="mind-command">
    </div>

    <div class="field hidden" id="field-args">
      <label for="mind-args">Arguments, one per line (optional)</label>
      <span class="hint">Passed directly to the program as an exact list without a shell. Write "" on a line for an empty argument.</span>
      <textarea id="mind-args" rows="4"></textarea>
    </div>

    <div>
      <button type="submit" class="primary">Save mind</button>
    </div>
  </div>
</form>"#,
    )
}

pub async fn page_limits() -> Html<String> {
    render_shell(
        "limits",
        "Limits",
        r#"<h1>Limits</h1>
<p class="lead">These limits apply to everyone on the game page so a runaway wish or game cannot spend more AI calls than you expect.</p>
<form id="limits-form" class="stack">
  <div class="field">
    <label for="mind-calls-per-hour">Calls to the mind each hour, of any kind</label>
    <span class="hint">Default is 200. Applies to wishes and in-game questions combined.</span>
    <input type="number" id="mind-calls-per-hour" min="0" max="5000" required>
  </div>
  <div class="field">
    <label for="rounds-per-wish">Steps a mind may take for one wish</label>
    <span class="hint">Default is 24. Higher numbers allow larger rewrites.</span>
    <input type="number" id="rounds-per-wish" min="1" max="200" required>
  </div>
  <div class="field">
    <label for="ask-per-hour">In-game questions to the mind each hour</label>
    <span class="hint">Default is 60. Used when the game asks the mind for names, stories or replies.</span>
    <input type="number" id="ask-per-hour" min="0" max="1000" required>
  </div>
  <div class="field">
    <label for="ask-max-chars">Maximum length of each in-game question, in characters</label>
    <span class="hint">Default is 8000 characters.</span>
    <input type="number" id="ask-max-chars" min="100" max="200000" required>
  </div>
  <div class="field">
    <label for="command-timeout-secs">Time limit for a mind to answer, in seconds</label>
    <span class="hint">Default is 600 seconds (10 minutes). Thinking does not count as silence, and Stop is always available.</span>
    <input type="number" id="command-timeout-secs" min="5" max="1800" required>
  </div>
  <div>
    <button type="submit" class="primary">Save limits</button>
  </div>
</form>"#,
    )
}

pub async fn page_recovery() -> Html<String> {
    render_shell(
        "recovery",
        "Recovery",
        r#"<h1>Recovery</h1>
<p class="lead">Every version of your game is kept here. Returning to an earlier version never erases later ones; your next wish simply grows a new branch from there.</p>
<p>
  <label class="inline-check">
    <input type="checkbox" id="show-all-fates">
    <span>Show kept hand edits, unchosen variants and versions that did not survive</span>
  </label>
</p>
<ul id="lives-list" class="list"></ul>"#,
    )
}

pub async fn page_seeds() -> Html<String> {
    render_shell(
        "seeds",
        "Seeds",
        r#"<h1>Seeds</h1>
<p class="lead">Exporting and growing shared seeds will arrive in a later update.</p>
<p><a href="/recovery">View your versions in Recovery</a></p>"#,
    )
}

pub async fn page_core() -> Html<String> {
    render_shell(
        "core",
        "Core",
        r#"<h1>Rebuilding the core</h1>
<p class="lead">Rebuilding the Rust simulation and kernel from inside Evolutio will arrive in a later update.</p>
<p><a href="/minds">Return to Minds</a></p>"#,
    )
}
