use axum::http::{HeaderValue, header};
use axum::response::{Html, IntoResponse, Response};

const KEEPER_CSS: &str = include_str!("../../assets/keeper/keeper.css");
const KEEPER_JS: &str = include_str!("../../assets/keeper/keeper.js");
const FONT_WOFF2: &[u8] = include_bytes!("../../assets/fonts/FamiljenGrotesk.woff2");
const FONT_LICENSE: &str = include_str!("../../assets/fonts/OFL.txt");
const LICENSE: &str = include_str!(concat!(env!("OUT_DIR"), "/LICENSE"));
const THIRD_PARTY_LICENSES: &str = include_str!(concat!(env!("OUT_DIR"), "/THIRD-PARTY-LICENSES"));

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
    licence_page("SIL Open Font Licence", FONT_LICENSE)
}

pub async fn serve_license() -> Response {
    licence_page("Licence", LICENSE)
}

pub async fn serve_third_party_licenses() -> Response {
    licence_page("Third-party licences", THIRD_PARTY_LICENSES)
}

/// A page like the others, because the app window has no Back button to leave a bare text with.
fn licence_page(title: &str, text: &str) -> Response {
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let body = format!(r#"<h1>{title}</h1><pre class="licence">{text}</pre>"#);
    render_shell("licences", title, &body).into_response()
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
        "{}{}{}{}{}",
        nav_item("minds", "Minds"),
        nav_item("limits", "Limits"),
        nav_item("recovery", "Recovery"),
        nav_item("seeds", "Seeds"),
        nav_item("core", "Core"),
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
      Evolutio is free to use, change and share (<a href="/license">MIT licence</a>) &middot; Typeface: Familjen Grotesk (<a href="/fonts/OFL.txt">SIL Open Font Licence</a>) &middot; <a href="/third-party-licenses">Third-party licences</a>.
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
        r#"<section id="connected-section" class="hidden">
  <h2>Connected now</h2>
  <ul id="minds-list" class="list"></ul>
</section>

<section id="minds-step-choose">
  <h1>Which AI do you use?</h1>
  <p class="lead">Pick an AI helper to turn your wishes into changes in the game. Without one, the first cell still lives and evolves on its own.</p>

  <div id="found-section" class="hidden">
    <h2>Found on this computer</h2>
    <p class="note">Already ready on this computer. Pick one to connect in a single step.</p>
    <ul id="discovered-list" class="choice-list"></ul>
  </div>

  <div id="services-section">
    <h2>Pick a service</h2>
    <ul id="services-list" class="choice-list"></ul>
    <p class="other-wrap">
      <button type="button" id="open-other-btn" class="quiet">Other (advanced)</button>
      <button type="button" id="discover-btn" class="quiet">Look again on this computer</button>
    </p>
  </div>
</section>

<section id="minds-step-setup" class="hidden">
  <p><button type="button" id="setup-back-btn" class="quiet">&larr; Choose a different AI</button></p>
  <h1 id="setup-heading">Connect your AI</h1>
  <p id="setup-summary" class="lead"></p>

  <div id="setup-guide" class="guide-block hidden"></div>
  <div id="setup-feedback" class="feedback hidden" role="alert"></div>

  <form id="setup-form" class="stack">
    <div class="field hidden" id="setup-field-key">
      <label for="setup-key">Secret access key</label>
      <span class="hint" id="setup-key-hint">Paste the secret key from your provider's account page.</span>
      <input type="password" id="setup-key" autocomplete="off">
      <p id="keychain-inline-note" class="keychain-note"></p>
    </div>

    <div class="field hidden" id="setup-field-local-url">
      <label for="setup-local-app">Local AI app</label>
      <span class="hint">Pick the app running on this computer, then check for ready models.</span>
      <div class="step-choices" id="local-app-choices" role="group" aria-label="Local AI app">
        <button type="button" data-local-app="lmstudio" aria-pressed="false">LM Studio</button>
        <button type="button" data-local-app="ollama" aria-pressed="true">Ollama</button>
      </div>
      <div class="inline-actions">
        <button type="button" id="check-local-btn">Check if it is running</button>
        <button type="button" id="get-ollama-btn" class="quiet">Get Ollama</button>
        <button type="button" id="get-lmstudio-btn" class="quiet">Get LM Studio</button>
      </div>
    </div>

    <div class="field hidden" id="setup-field-model">
      <label for="setup-model">Model</label>
      <span class="hint" id="setup-model-hint">Load the models available on your account, or type one by name.</span>
      <div class="model-row">
        <input type="text" id="setup-model" list="setup-model-options" placeholder="Choose or type a model">
        <button type="button" id="setup-load-models-btn">Load models</button>
      </div>
      <datalist id="setup-model-options"></datalist>
    </div>

    <div class="field" id="setup-field-name">
      <label for="setup-name">Label</label>
      <span class="hint">Shown when you look back at your versions.</span>
      <input type="text" id="setup-name" required>
    </div>

    <div class="inline-actions">
      <button type="submit" id="setup-submit-btn" class="primary">Connect and test</button>
      <button type="button" id="setup-retest-btn" class="hidden">Test again</button>
    </div>
  </form>
</section>

<section id="minds-step-other" class="hidden">
  <p><button type="button" id="other-back-btn" class="quiet">&larr; Back to main choices</button></p>
  <h1>Other (advanced)</h1>
  <p class="lead">For experts: connect any custom endpoint, base URL, or local CLI command with an exact argument list.</p>

  <div class="step-choices" role="group" aria-label="Connection kind">
    <button type="button" data-kind-choice="anthropic" aria-pressed="false">Anthropic API</button>
    <button type="button" data-kind-choice="command" aria-pressed="false">CLI command</button>
    <button type="button" data-kind-choice="gemini" aria-pressed="false">Gemini API</button>
    <button type="button" data-kind-choice="openai" aria-pressed="true">OpenAI-compatible endpoint</button>
  </div>

  <div id="other-feedback" class="feedback hidden" role="alert"></div>

  <form id="add-mind-form" class="stack">
    <input type="hidden" id="mind-kind" value="openai">
    <div class="field">
      <label for="mind-name">Name</label>
      <input type="text" id="mind-name" required>
    </div>

    <div class="field" id="other-field-url">
      <label for="mind-url">Base URL / endpoint</label>
      <span class="hint">Changing this later clears any saved key.</span>
      <input type="url" id="mind-url" value="https://api.openai.com/v1">
    </div>

    <div class="field" id="other-field-key">
      <label for="mind-key">API key or token (optional for local servers)</label>
      <input type="password" id="mind-key" autocomplete="off">
      <p id="other-keychain-note" class="keychain-note"></p>
    </div>

    <div class="field" id="other-field-model">
      <label for="mind-model">Model</label>
      <div class="model-row">
        <input type="text" id="mind-model" list="other-model-options">
        <button type="button" id="other-load-models-btn">Load models</button>
      </div>
      <datalist id="other-model-options"></datalist>
    </div>

    <div class="field hidden" id="other-field-command">
      <label for="mind-command">Command program path or name</label>
      <span class="hint">Runs directly without a shell. Pass flags that disable file, shell, and MCP tools if the tool offers them.</span>
      <input type="text" id="mind-command">
    </div>

    <div class="field hidden" id="other-field-args">
      <label for="mind-args">Arguments, one per line (optional)</label>
      <span class="hint">Passed as an exact argument list. Write "" on a line for an empty argument.</span>
      <textarea id="mind-args" rows="4"></textarea>
    </div>

    <div class="inline-actions">
      <button type="submit" id="other-submit-btn" class="primary">Save and test</button>
      <button type="button" id="other-retest-btn" class="hidden">Test again</button>
    </div>
  </form>
</section>"#,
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
<ul id="lives-list" class="list"></ul>

<h2>Earlier moments of your world</h2>
<p class="note">Evolutio keeps snapshots before each new version and spaced checkpoints over time. Bringing back an earlier moment keeps the moment you are replacing too.</p>
<ul id="moments-list" class="list"></ul>"#,
    )
}

pub async fn page_seeds() -> Html<String> {
    render_shell(
        "seeds",
        "Seeds",
        r#"<h1>Seeds</h1>
<p class="lead">Export your current version as a single <code>.evolutio</code> file to share, or grow a seed someone shared with you. Growing a seed always starts a separate tree so your own game and worlds are never replaced.</p>

<h2>Export your current game</h2>
<p id="seed-current-info" class="note"></p>
<div class="stack">
  <label class="inline-check">
    <input type="checkbox" id="seed-include-world" checked>
    <span>Include the current living world</span>
  </label>
  <label class="inline-check">
    <input type="checkbox" id="seed-include-memory">
    <span>Include personal notes about you (<code>memory/player.md</code>) — off by default for privacy</span>
  </label>
  <div>
    <button type="button" id="seed-export-btn" class="primary">Export .evolutio seed</button>
  </div>
</div>

<h2>Grow a shared seed</h2>
<p class="note">Seeds from other people are inspected first. Any changed Rust core files are stripped unless you explicitly allow them below, and core code is never compiled automatically.</p>
<div class="stack">
  <div class="field">
    <label for="seed-file">Choose a .evolutio seed file</label>
    <input type="file" id="seed-file" accept=".evolutio,application/octet-stream">
  </div>
</div>

<section id="seed-inspect-section" class="guide-block hidden">
  <h2 id="seed-inspect-title" style="margin-top:0"></h2>
  <p id="seed-inspect-note" class="note"></p>
  <p id="seed-inspect-meta" class="note"></p>
  <div id="seed-core-warning" class="feedback hidden">
    <p><strong>This seed contains modified Rust core code:</strong></p>
    <ul id="seed-core-files"></ul>
    <p>Leave the box below unchecked to grow only the browser game safely with the built-in core.</p>
    <label class="inline-check">
      <input type="checkbox" id="seed-allow-core">
      <span>Keep these Rust core files in the new tree (still never compiled without your permission in Core)</span>
    </label>
  </div>
  <div id="seed-mind-warning" class="feedback hidden">
    <p><strong>This seed contains custom instructions for your AI mind:</strong></p>
    <ul id="seed-mind-files"></ul>
    <p>By default, Evolutio uses its own built-in guides so a shared seed cannot steer your AI unexpectedly.</p>
    <label class="inline-check">
      <input type="checkbox" id="seed-allow-mind-guides">
      <span>Use this seed's custom AI instructions instead of Evolutio's built-in guides</span>
    </label>
  </div>
  <p id="seed-memory-note" class="note hidden"></p>
  <div class="inline-actions" style="margin-top:0.85rem">
    <button type="button" id="seed-grow-btn" class="primary">Grow this seed as a new tree</button>
  </div>
</section>"#,
    )
}

pub async fn page_core() -> Html<String> {
    render_shell(
        "core",
        "Core",
        r#"<h1>Core rebuilds</h1>
<p class="lead">Rebuilding the Rust simulation engine or kernel runs native code on your computer, so Evolutio always asks for your permission here first. The built-in core is never overwritten.</p>

<section id="core-fallback-section" class="feedback hidden">
  <p id="core-fallback-text"></p>
</section>

<section id="core-upgrade-section" class="guide-block hidden">
  <h2 style="margin-top:0">New release core available</h2>
  <p id="core-upgrade-text"></p>
  <div class="inline-actions">
    <button type="button" id="core-upgrade-switch-btn" class="primary">Switch to the new release core</button>
    <button type="button" id="core-upgrade-keep-btn" class="quiet">Keep my custom core</button>
  </div>
</section>

<section id="core-pending-section" class="hidden">
  <h2>Waiting for your permission</h2>
  <div id="core-pending-box" class="guide-block"></div>
  <div class="inline-actions">
    <button type="button" id="core-allow-btn" class="primary">Allow this rebuild</button>
    <button type="button" id="core-decline-btn" class="quiet">Decline</button>
  </div>
</section>

<h2>Active core</h2>
<p id="core-active-note" class="note"></p>
<p class="inline-actions">
  <button type="button" id="core-revert-btn" class="hidden">Switch back to built-in core</button>
  <button type="button" id="core-restore-reverted-btn" class="hidden primary">Switch back to my rebuilt core</button>
</p>

<h2>What this computer can rebuild</h2>
<p id="core-caps-note" class="note"></p>

<h2>Rust compiler</h2>
<p id="core-toolchain-note" class="note"></p>
<p><button type="button" id="core-install-tc-btn" class="hidden">Download a private Rust toolchain into Evolutio's folder</button></p>"#,
    )
}
