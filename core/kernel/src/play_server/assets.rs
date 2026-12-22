use std::sync::Arc;

use axum::extract::{OriginalUri, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};

use crate::AppState;
use crate::paths::normalize_http_subpath;

/// Injected as the first script in all `game/` HTML and trial `frame/` HTML.
/// Catches runtime errors, promise rejections, console.error, failed script/module/style loads
/// (capture phase + PerformanceResourceTiming), counts the page's own animation frames, verifies
/// visible output (preventing blank games), and pauses cleanly while the window is hidden.
const PROBE_JS: &str = r#"(function () {
  var params = new URLSearchParams(location.search);
  var trialId = params.get("trialId");
  if (!trialId) return;
  var m = location.pathname.match(/^\/at\/([^/]+)\/(game|frame)\//);
  if (!m) return;
  var candidate = m[1];
  var kind = m[2];
  var errors = [];
  var pageFrames = 0;
  var sentFinal = false;
  var timerId = null;

  function recordError(msg) {
    var clean = String(msg || "Unknown error").slice(0, 400);
    if (errors.length < 20 && errors.indexOf(clean) === -1) {
      errors.push(clean);
    }
    if (!sentFinal && errors.length === 1) {
      if (timerId) clearTimeout(timerId);
      timerId = setTimeout(finishNow, 250);
    }
  }

  // Capture phase catches failed <script>, <link>, <img> loads (B2).
  window.addEventListener("error", function (ev) {
    if (ev && ev.target && ev.target !== window && ev.target.tagName) {
      var tag = ev.target.tagName.toLowerCase();
      var src = ev.target.src || ev.target.href || "(unknown)";
      recordError("Failed to load " + tag + ": " + src);
      return;
    }
    recordError((ev && (ev.message || (ev.error && ev.error.message))) || "Runtime error");
  }, true);

  window.addEventListener("unhandledrejection", function (ev) {
    var r = ev && ev.reason;
    recordError((r && r.message) || String(r || "Unhandled promise rejection"));
  });

  var origConsoleError = console.error;
  console.error = function () {
    try {
      var parts = Array.prototype.slice.call(arguments).map(function (a) {
        return typeof a === "string" ? a : JSON.stringify(a);
      });
      recordError("console.error: " + parts.join(" "));
    } catch (_) {
      recordError("console.error");
    }
    if (origConsoleError) return origConsoleError.apply(console, arguments);
  };

  // Count frames scheduled by the game/frame code itself (not the probe!).
  var origRAF = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = function (cb) {
    return origRAF(function (ts) {
      pageFrames += 1;
      return cb(ts);
    });
  };

  function checkFailedResources() {
    try {
      var entries = performance.getEntriesByType("resource") || [];
      for (var i = 0; i < entries.length; i++) {
        var e = entries[i];
        if (typeof e.responseStatus === "number" && e.responseStatus >= 400) {
          recordError("Failed to load resource (HTTP " + e.responseStatus + "): " + e.name);
        }
      }
    } catch (_) {}
  }

  function hasVisibleContent() {
    if (kind === "frame") {
      return pageFrames > 0;
    }
    try {
      var canvases = document.querySelectorAll("canvas");
      for (var i = 0; i < canvases.length; i++) {
        var c = canvases[i];
        if (!c.width || !c.height) continue;
        var probe = document.createElement("canvas");
        probe.width = 32;
        probe.height = 32;
        var pctx = probe.getContext("2d");
        if (!pctx) continue;
        pctx.drawImage(c, 0, 0, 32, 32);
        var data = pctx.getImageData(0, 0, 32, 32).data;
        var nonTransparent = false;
        var firstR = data[0], firstG = data[1], firstB = data[2], firstA = data[3];
        var varied = false;
        for (var j = 0; j < data.length; j += 4) {
          if (data[j + 3] > 0) nonTransparent = true;
          if (data[j] !== firstR || data[j + 1] !== firstG || data[j + 2] !== firstB || data[j + 3] !== firstA) {
            varied = true;
            break;
          }
        }
        if (nonTransparent && (varied || pageFrames > 0)) return true;
      }
      if (pageFrames > 0) {
        var bodyText = (document.body && document.body.innerText || "").trim();
        var hasSvg = document.querySelector("svg") !== null;
        if (bodyText.length > 0 || hasSvg) return true;
      }
    } catch (_) {}
    return false;
  }

  function capturePortrait() {
    if (kind !== "game") return null;
    try {
      var src = document.querySelector("canvas");
      if (!src || !src.width || !src.height) return null;
      var out = document.createElement("canvas");
      out.width = 240;
      out.height = 240;
      var ctx = out.getContext("2d");
      if (!ctx) return null;
      ctx.drawImage(src, 0, 0, out.width, out.height);
      var webp = out.toDataURL("image/webp", 0.82);
      if (webp && webp.indexOf("data:image/webp") === 0) return webp;
      return out.toDataURL("image/png");
    } catch (_) {
      return null;
    }
  }

  function postReport(payload) {
    fetch("/api/probe", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(payload)
    }).catch(function () {});
  }

  function finishNow() {
    if (sentFinal) return;
    if (document.hidden || document.visibilityState === "hidden") {
      waitForVisible();
      return;
    }
    sentFinal = true;
    checkFailedResources();
    var visible = hasVisibleContent();
    if (errors.length === 0 && !visible) {
      errors.push("Page drew nothing visible during the trial.");
    }
    if (errors.length === 0 && pageFrames === 0) {
      errors.push("Page drew 0 animation frames during the trial.");
    }
    var ok = errors.length === 0 && visible && pageFrames > 0;
    postReport({
      trialId: trialId,
      candidate: candidate,
      kind: kind,
      status: "done",
      visibilityState: document.visibilityState || "visible",
      ok: ok,
      visible: visible,
      errors: errors,
      frames: pageFrames,
      portrait: ok ? capturePortrait() : null
    });
  }

  function startCountdown() {
    if (sentFinal) return;
    if (timerId) clearTimeout(timerId);
    timerId = setTimeout(finishNow, 3000);
  }

  function waitForVisible() {
    if (sentFinal) return;
    if (timerId) {
      clearTimeout(timerId);
      timerId = null;
    }
    postReport({
      trialId: trialId,
      candidate: candidate,
      kind: kind,
      status: "hidden",
      visibilityState: document.visibilityState || "hidden",
      ok: false,
      visible: false,
      errors: [],
      frames: pageFrames,
      portrait: null
    });
  }

  document.addEventListener("visibilitychange", function () {
    if (sentFinal) return;
    if (document.hidden || document.visibilityState === "hidden") {
      waitForVisible();
    } else {
      startCountdown();
    }
  });

  if (document.hidden || document.visibilityState === "hidden") {
    waitForVisible();
  } else {
    startCountdown();
  }
})();
"#;

/// Kernel-owned reload guard injected into live `/frame/` HTML (B5a).
/// Even if a broken frame update crashes `frame/main.js`, this tiny guard polls `/api/status`
/// and reloads the browser tab automatically when the kernel rolls back `frameGeneration`.
const FRAME_GUARD_JS: &str = r#"(function () {
  var bootGen = null;
  function check() {
    fetch("/api/status", { credentials: "same-origin", cache: "no-store" })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (st) {
        if (!st || typeof st.frameGeneration !== "number") return;
        if (bootGen === null) {
          bootGen = st.frameGeneration;
        } else if (st.frameGeneration !== bootGen) {
          location.reload();
        }
      })
      .catch(function () {});
  }
  check();
  setInterval(check, 1500);
})();
"#;

pub async fn serve_probe_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        )],
        PROBE_JS,
    )
        .into_response()
}

pub async fn serve_frame_guard_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        )],
        FRAME_GUARD_JS,
    )
        .into_response()
}

pub async fn serve_at_root(Path(id): Path<String>) -> Response {
    Redirect::to(&format!("/at/{id}/game/")).into_response()
}

pub async fn serve_at_path(
    State(state): State<Arc<AppState>>,
    Path((id, _rest)): Path<(String, String)>,
    OriginalUri(orig): OriginalUri,
) -> Response {
    let prefix = format!("/at/{id}/");
    let raw_tail = match orig.path().strip_prefix(&prefix) {
        Some(t) => t,
        None => return (StatusCode::BAD_REQUEST, "Invalid path.").into_response(),
    };
    let clean_id = match normalize_http_subpath(&id, false) {
        Ok(i) if !i.contains('/') => i,
        _ => return (StatusCode::BAD_REQUEST, "Invalid identifier.").into_response(),
    };
    let effective_rel = match resolve_file_subpath(raw_tail) {
        Ok(p) => p,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid path.").into_response(),
    };

    let data = {
        let store = state.store.lock().unwrap();
        match store.read_life_file(&clean_id, &effective_rel) {
            Ok(Some(bytes)) => Ok(Some(bytes)),
            Ok(None) => store.read_candidate_file(&clean_id, &effective_rel),
            Err(e) => Err(e),
        }
    };

    let bytes = match data {
        Ok(Some(b)) => b,
        Ok(None) => return (StatusCode::NOT_FOUND, "Not found.").into_response(),
        Err(_) => return (StatusCode::FORBIDDEN, "Access denied.").into_response(),
    };

    let script = if effective_rel.ends_with(".html")
        && (effective_rel.starts_with("game/") || effective_rel.starts_with("frame/"))
    {
        Some("/_probe.js")
    } else {
        None
    };
    build_asset_response(&effective_rel, bytes, script)
}

pub async fn serve_current_path(
    State(state): State<Arc<AppState>>,
    OriginalUri(orig): OriginalUri,
) -> Response {
    let raw = orig.path().trim_start_matches('/');
    let effective_rel = match resolve_file_subpath(raw) {
        Ok(p) => p,
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid path.").into_response(),
    };

    let data = {
        let store = state.store.lock().unwrap();
        let cur_id = store.current_life_id().to_string();
        store.read_life_file(&cur_id, &effective_rel)
    };

    let bytes = match data {
        Ok(Some(b)) => b,
        Ok(None) => return (StatusCode::NOT_FOUND, "Not found.").into_response(),
        Err(_) => return (StatusCode::FORBIDDEN, "Access denied.").into_response(),
    };

    let script = if effective_rel.ends_with(".html") {
        if effective_rel.starts_with("game/") {
            Some("/_probe.js")
        } else if effective_rel.starts_with("frame/") {
            Some("/_frame_guard.js")
        } else {
            None
        }
    } else {
        None
    };
    build_asset_response(&effective_rel, bytes, script)
}

fn resolve_file_subpath(raw_tail: &str) -> Result<String, ()> {
    let wants_index = raw_tail.is_empty() || raw_tail.ends_with('/');
    let norm = normalize_http_subpath(raw_tail, wants_index).map_err(|_| ())?;
    if wants_index {
        if norm.is_empty() {
            Ok("frame/index.html".to_string())
        } else {
            Ok(format!("{norm}/index.html"))
        }
    } else {
        Ok(norm)
    }
}

fn build_asset_response(rel_path: &str, bytes: Vec<u8>, inject_script: Option<&str>) -> Response {
    let content_type = content_type_for_path(rel_path);
    let body = if let Some(src) = inject_script {
        let html = String::from_utf8_lossy(&bytes);
        inject_head_script(&html, src).into_bytes()
    } else {
        bytes
    };
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response()
}

pub fn inject_head_script(html: &str, src: &str) -> String {
    let tag = format!(r#"<script src="{src}"></script>"#);
    let lower = html.to_ascii_lowercase();
    if let Some(pos) = lower.find("<head>") {
        let idx = pos + "<head>".len();
        let mut out = String::with_capacity(html.len() + tag.len() + 1);
        out.push_str(&html[..idx]);
        out.push_str(&tag);
        out.push_str(&html[idx..]);
        return out;
    }
    if let Some(pos) = lower.find("<head ")
        && let Some(end) = lower[pos..].find('>')
    {
        let idx = pos + end + 1;
        let mut out = String::with_capacity(html.len() + tag.len() + 1);
        out.push_str(&html[..idx]);
        out.push_str(&tag);
        out.push_str(&html[idx..]);
        return out;
    }
    format!("{tag}\n{html}")
}

fn content_type_for_path(path: &str) -> &'static str {
    let ext = path
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "md" | "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
