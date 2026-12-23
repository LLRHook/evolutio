use std::sync::Arc;

use axum::extract::{OriginalUri, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};

use crate::AppState;
use crate::paths::normalize_http_subpath;

/// Injected as the first script in all `game/` HTML and trial `frame/` HTML.
/// Catches runtime errors, promise rejections, console.error, failed script/module/style loads
/// (capture phase + PerformanceResourceTiming), waits up to 30 s for the first genuinely visible
/// picture (progress-aware, pausing while hidden), then watches 3 s from that first picture so
/// slow machines never reject good versions and blank/hidden-text pages never pass.
const PROBE_JS: &str = r#"(function () {
  var params = new URLSearchParams(location.search);
  var trialId = params.get("trialId");
  if (!trialId) return;
  var m = location.pathname.match(/^\/at\/([^/]+)\/(game|frame)\//);
  if (!m) return;
  var candidate = m[1];
  var kind = m[2];
  var rawWaitLimit = parseInt(params.get("waitLimitMs") || "", 10);
  var FIRST_PICTURE_LIMIT_MS = (rawWaitLimit >= 1000 && rawWaitLimit <= 120000) ? rawWaitLimit : 30000;
  var STABLE_WATCH_MS = 3000;
  var POLL_MS = 150;
  var PROGRESS_INTERVAL_MS = 2000;

  var errors = [];
  var pageFrames = 0;
  var sentFinal = false;
  var errorTimerId = null;
  var pollTimerId = null;
  var lastTickAt = null;
  var visibleElapsedMs = 0;
  var firstPictureAtMs = null;
  var stableWatchMs = 0;
  var lastProgressSentAtMs = 0;

  function recordError(msg) {
    var clean = String(msg || "Unknown error").slice(0, 400);
    if (errors.length < 20 && errors.indexOf(clean) === -1) {
      errors.push(clean);
    }
    if (!sentFinal && errors.length === 1) {
      stopPolling();
      if (errorTimerId) clearTimeout(errorTimerId);
      errorTimerId = setTimeout(function () { finishNow(false); }, 250);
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

  function isElementReallyVisible(el) {
    if (!el || el.nodeType !== 1) return false;
    var cur = el;
    while (cur && cur.nodeType === 1) {
      var st = window.getComputedStyle(cur);
      if (!st) return false;
      if (st.display === "none" || st.visibility === "hidden" || st.visibility === "collapse") {
        return false;
      }
      var op = parseFloat(st.opacity);
      if (!isNaN(op) && op <= 0.02) {
        return false;
      }
      cur = cur.parentElement;
    }
    var rect = el.getBoundingClientRect();
    if (!rect || rect.width <= 1 || rect.height <= 1) return false;
    var vw = window.innerWidth || document.documentElement.clientWidth || 0;
    var vh = window.innerHeight || document.documentElement.clientHeight || 0;
    if (vw > 0 && vh > 0) {
      if (rect.bottom <= 0 || rect.right <= 0 || rect.top >= vh || rect.left >= vw) {
        return false;
      }
    }
    return true;
  }

  function hasTrulyVisibleText() {
    if (!document.body || !document.createTreeWalker) return false;
    var walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, null);
    var node;
    while ((node = walker.nextNode())) {
      if (!node.nodeValue || !node.nodeValue.trim()) continue;
      var parent = node.parentElement;
      if (!parent) continue;
      var tag = parent.tagName;
      if (tag === "SCRIPT" || tag === "STYLE" || tag === "NOSCRIPT" || tag === "TEMPLATE") continue;
      if (isElementReallyVisible(parent)) return true;
    }
    return false;
  }

  function hasTrulyVisibleSvg() {
    var svgs = document.querySelectorAll("svg");
    for (var i = 0; i < svgs.length; i++) {
      var s = svgs[i];
      if (!isElementReallyVisible(s)) continue;
      if (s.querySelector("path, circle, rect, line, polygon, polyline, ellipse, text")) {
        return true;
      }
    }
    return false;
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
        if (!isElementReallyVisible(c)) continue;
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
          var diff =
            Math.abs(data[j] - firstR) +
            Math.abs(data[j + 1] - firstG) +
            Math.abs(data[j + 2] - firstB) +
            Math.abs(data[j + 3] - firstA);
          if (diff >= 6) {
            varied = true;
            break;
          }
        }
        if (nonTransparent && varied) return true;
      }
      if (hasTrulyVisibleText() || hasTrulyVisibleSvg()) return true;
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

  function stopPolling() {
    if (pollTimerId) {
      clearInterval(pollTimerId);
      pollTimerId = null;
    }
    lastTickAt = null;
  }

  function finishNow(timedOutWaitingForPicture) {
    if (sentFinal) return;
    if (errors.length === 0 && (document.hidden || document.visibilityState === "hidden")) {
      waitForVisible();
      return;
    }
    sentFinal = true;
    stopPolling();
    if (errorTimerId) {
      clearTimeout(errorTimerId);
      errorTimerId = null;
    }
    checkFailedResources();
    var visible = hasVisibleContent();
    var noPictureTimeout = false;
    var elapsedSec = (visibleElapsedMs / 1000).toFixed(1);
    if (errors.length === 0 && !visible) {
      noPictureTimeout = Boolean(timedOutWaitingForPicture) || firstPictureAtMs === null;
      if (firstPictureAtMs === null) {
        if (pageFrames > 0) {
          errors.push(
            "Page never drew a varied visible picture after waiting " +
              elapsedSec +
              " s (" +
              pageFrames +
              " animation frames ran, but the screen stayed blank or uniform)."
          );
        } else {
          errors.push(
            "Page never drew a visible picture after waiting " +
              elapsedSec +
              " s (0 animation frames)."
          );
        }
      } else {
        errors.push(
          "Page drew a first picture at " +
            (firstPictureAtMs / 1000).toFixed(1) +
            " s, then went blank or uniform before the 3.0 s watch finished."
        );
      }
    }
    if (errors.length === 0 && kind === "frame" && pageFrames === 0) {
      errors.push("Frame drew 0 animation frames after waiting " + elapsedSec + " s.");
    }
    var ok = errors.length === 0 && visible && (kind !== "frame" || pageFrames > 0);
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
      firstPictureMs: firstPictureAtMs,
      elapsedMs: Math.round(visibleElapsedMs),
      noPictureTimeout: noPictureTimeout,
      portrait: ok ? capturePortrait() : null
    });
  }

  function tick() {
    if (sentFinal) return;
    if (document.hidden || document.visibilityState === "hidden") {
      waitForVisible();
      return;
    }
    var now = performance.now();
    var dt = lastTickAt === null ? 0 : Math.max(0, Math.min(1000, now - lastTickAt));
    lastTickAt = now;
    visibleElapsedMs += dt;

    checkFailedResources();
    if (errors.length > 0) {
      return;
    }

    if (firstPictureAtMs === null) {
      if (hasVisibleContent()) {
        firstPictureAtMs = Math.round(visibleElapsedMs);
        stableWatchMs = 0;
        lastProgressSentAtMs = visibleElapsedMs;
        postReport({
          trialId: trialId,
          candidate: candidate,
          kind: kind,
          status: "progress",
          visibilityState: document.visibilityState || "visible",
          ok: false,
          visible: true,
          errors: [],
          frames: pageFrames,
          firstPictureMs: firstPictureAtMs,
          elapsedMs: Math.round(visibleElapsedMs),
          portrait: null
        });
        return;
      }

      if (visibleElapsedMs - lastProgressSentAtMs >= PROGRESS_INTERVAL_MS) {
        lastProgressSentAtMs = visibleElapsedMs;
        postReport({
          trialId: trialId,
          candidate: candidate,
          kind: kind,
          status: "progress",
          visibilityState: document.visibilityState || "visible",
          ok: false,
          visible: false,
          errors: [],
          frames: pageFrames,
          firstPictureMs: null,
          elapsedMs: Math.round(visibleElapsedMs),
          portrait: null
        });
      }

      if (visibleElapsedMs >= FIRST_PICTURE_LIMIT_MS) {
        finishNow(true);
      }
      return;
    }

    stableWatchMs += dt;
    if (stableWatchMs >= STABLE_WATCH_MS) {
      finishNow(false);
    }
  }

  function startPolling() {
    if (sentFinal || pollTimerId) return;
    lastTickAt = performance.now();
    pollTimerId = setInterval(tick, POLL_MS);
  }

  function waitForVisible() {
    if (sentFinal) return;
    stopPolling();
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
      firstPictureMs: firstPictureAtMs,
      elapsedMs: Math.round(visibleElapsedMs),
      portrait: null
    });
  }

  document.addEventListener("visibilitychange", function () {
    if (sentFinal) return;
    if (document.hidden || document.visibilityState === "hidden") {
      waitForVisible();
    } else {
      startPolling();
    }
  });

  if (document.hidden || document.visibilityState === "hidden") {
    waitForVisible();
  } else {
    startPolling();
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
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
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
