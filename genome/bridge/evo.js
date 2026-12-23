// Evolutio bridge: the small library game and frame use to talk to the kernel.
// Enforces the "A world is never lost" contract: single onSave handler, extras store
// (evo.keep/evo.kept up to 256 KiB), save gating until evo.load() resolves, evo.cannotOpen,
// birth save replies, live frame clearance, and global Ctrl/Cmd+E & Escape forwarding.

const params = new URLSearchParams(location.search);
const isTrial = location.pathname.startsWith("/at/") || params.has("trialId");
const isProbeTrial = params.has("trialId");

const EXTRAS_MAGIC = [0x45, 0x56, 0x58, 0x31]; // "EVX1"
const MAX_EXTRAS_BYTES = 256 * 1024;
const HELD_WISH_FALLBACK_KEY = "evolutio_held_wish_v1";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

const listeners = new Map();
const frameSpace = { bottom: 96 };
let saveHandler = null;
let eventSource = null;
let knownLifeId = "";
let lifeIdPromise = null;
let loadedSaveEpoch = 0;
let loadResolved = false;
let saveBlocked = false;
let cannotOpenReason = "";
let extrasStore = {};
let playerAway = false;

function hasMagic(bytes, magic) {
  if (!bytes || bytes.byteLength < magic.length) return false;
  for (let i = 0; i < magic.length; i++) if (bytes[i] !== magic[i]) return false;
  return true;
}

function packExtrasEnvelope(payload) {
  const keys = Object.keys(extrasStore);
  if (keys.length === 0) return payload;
  const metaBytes = encoder.encode(JSON.stringify({ extras: extrasStore }));
  if (metaBytes.byteLength > MAX_EXTRAS_BYTES + 64) {
    throw new Error("Stored extras exceed the 256 KiB limit.");
  }
  const out = new Uint8Array(8 + metaBytes.byteLength + payload.byteLength);
  out.set(EXTRAS_MAGIC, 0);
  new DataView(out.buffer).setUint32(4, metaBytes.byteLength, true);
  out.set(metaBytes, 8);
  out.set(payload, 8 + metaBytes.byteLength);
  return out;
}

function unpackExtrasEnvelope(raw) {
  if (!raw || raw.byteLength < 8 || !hasMagic(raw, EXTRAS_MAGIC)) {
    extrasStore = {};
    return raw;
  }
  const metaLen = new DataView(raw.buffer, raw.byteOffset, raw.byteLength).getUint32(4, true);
  if (8 + metaLen > raw.byteLength) {
    throw new Error("Corrupt extras envelope in save.");
  }
  const parsed = JSON.parse(decoder.decode(raw.subarray(8, 8 + metaLen)));
  extrasStore = parsed && parsed.extras && typeof parsed.extras === "object" ? { ...parsed.extras } : {};
  return raw.subarray(8 + metaLen);
}

function applyFrameSpace(bottom) {
  const px = Math.max(0, Math.round(Number(bottom) || 0));
  frameSpace.bottom = px;
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.style.setProperty("--evo-frame-bottom", `${px}px`);
  }
  dispatch("frame-space", { bottom: px });
}

if (typeof document !== "undefined" && document.documentElement) {
  document.documentElement.style.setProperty("--evo-frame-bottom", `${frameSpace.bottom}px`);
}

function ensureKnownLife() {
  if (knownLifeId) return Promise.resolve(knownLifeId);
  if (lifeIdPromise) return lifeIdPromise;
  lifeIdPromise = fetch("/api/status", { credentials: "same-origin" })
    .then((res) => (res.ok ? res.json() : null))
    .then((st) => {
      if (st && st.life && !knownLifeId) knownLifeId = st.life;
      if (st && st.saveEpoch && !loadedSaveEpoch) loadedSaveEpoch = Number(st.saveEpoch) || 0;
      return knownLifeId;
    })
    .catch(() => knownLifeId)
    .finally(() => {
      if (!knownLifeId) lifeIdPromise = null;
    });
  return lifeIdPromise;
}

if (!isTrial) void ensureKnownLife();

function ensureEventStream() {
  if (eventSource || isTrial) return;
  eventSource = new EventSource("/api/events", { withCredentials: true });
  const names = [
    "status", "say", "action", "trial", "litter",
    "born", "stillborn", "ask", "failed", "returned", "hand",
  ];
  for (const name of names) {
    eventSource.addEventListener(name, (ev) => {
      let data = null;
      try { data = ev.data ? JSON.parse(ev.data) : null; } catch { data = ev.data; }
      if (data && typeof data === "object") {
        if (name === "status" && data.life && !knownLifeId) knownLifeId = data.life;
        if (name === "status" && data.saveRequest && window.parent !== window) {
          void handleSaveRequest(data.request || data.saveRequestId || data.wish || "");
        }
      }
      dispatch(name, data);
    });
  }
}

function dispatch(event, data) {
  const set = listeners.get(event);
  if (!set) return;
  for (const fn of Array.from(set)) {
    try { fn(data); } catch (err) { console.error("evo listener error:", err); }
  }
}

async function reportSaveReply(reply) {
  if (window.parent && window.parent !== window) {
    window.parent.postMessage({ type: "evo:save-reply", ...reply }, location.origin);
  }
  try {
    await fetch("/api/save/reply", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(reply),
    });
  } catch {}
}

let saveReqInFlight = null;
let lastSaveReqAt = 0;

async function handleSaveRequest(requestId = "") {
  if (isTrial) return;
  if (saveReqInFlight) return saveReqInFlight;
  const now = Date.now();
  if (now - lastSaveReqAt < 350) return;
  lastSaveReqAt = now;
  saveReqInFlight = (async () => {
    if (saveBlocked) {
      await reportSaveReply({ status: "failed", reason: cannotOpenReason || "World could not open.", id: requestId });
      return;
    }
    if (!saveHandler) {
      await reportSaveReply({ status: "nothing", id: requestId });
      return;
    }
    try {
      const value = await saveHandler();
      if (value === undefined || value === null) {
        await reportSaveReply({ status: "nothing", id: requestId });
        return;
      }
      await evo.save(value, { request: requestId });
      await reportSaveReply({ status: "saved", id: requestId });
    } catch (err) {
      const reason = (err && err.message) || "Save failed.";
      console.error("evo onSave error:", err);
      await reportSaveReply({ status: "failed", reason, id: requestId });
    }
  })().finally(() => {
    saveReqInFlight = null;
  });
  return saveReqInFlight;
}

function isFromActiveGame(ev) {
  if (window.parent !== window) return true;
  const active = document.getElementById("game-frame");
  return Boolean(active && ev.source === active.contentWindow);
}

function isFromLiveStage(ev) {
  if (isFromActiveGame(ev)) return true;
  const staging = document.getElementById("game-staging");
  return Boolean(staging && ev.source === staging.contentWindow);
}

window.addEventListener("message", (ev) => {
  if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") return;
  if (ev.data.type === "evo:save-request") {
    void handleSaveRequest(ev.data.id || ev.data.request || "");
  } else if (ev.data.type === "evo:frame-space") {
    applyFrameSpace(ev.data.bottom);
  } else if (ev.data.type === "evo:away" && Boolean(ev.data.away) !== playerAway) {
    playerAway = Boolean(ev.data.away);
    dispatch("away", { away: playerAway });
  } else if (ev.data.type === "evo:suggest" && isFromActiveGame(ev)) {
    dispatch("suggest", ev.data.wishes);
  } else if (ev.data.type === "evo:filter" && isFromLiveStage(ev)) {
    dispatch("filter", ev.data.filter);
  }
});

// When the game loses the keyboard (the coil opens, another window comes forward), the
// key-up of a held key never reaches it. Send it here, so nothing keeps moving by itself.
const heldKeys = new Map();

function releaseHeldKeys() {
  const held = Array.from(heldKeys.values());
  heldKeys.clear();
  for (const init of held) {
    (document.activeElement || document.body || window).dispatchEvent(new KeyboardEvent("keyup", init));
  }
}

window.addEventListener("keydown", (ev) => {
  if (!ev.key) return;
  heldKeys.set(ev.code || ev.key, { key: ev.key, code: ev.code, keyCode: ev.keyCode, which: ev.which, bubbles: true });
}, true);
window.addEventListener("keyup", (ev) => heldKeys.delete(ev.code || ev.key), true);
window.addEventListener("blur", releaseHeldKeys);

// Forward Ctrl/Cmd+E and Escape from any game iframe to the frame without requiring game code.
if (window.parent && window.parent !== window && !isTrial) {
  window.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === "e") {
      ev.preventDefault();
      window.parent.postMessage({ type: "evo:toggle-coil" }, location.origin);
    } else if (ev.key === "Escape" && !ev.defaultPrevented) {
      window.parent.postMessage({ type: "evo:escape" }, location.origin);
    }
  });
}

async function postJson(path, body) {
  const res = await fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  const text = await res.text();
  let data = {};
  try { data = text ? JSON.parse(text) : {}; } catch { data = { raw: text }; }
  if (!res.ok) throw new Error(data.error || `Request failed (${res.status})`);
  return data;
}

export const evo = {
  trial: isTrial,
  probeTrial: isProbeTrial,
  frameSpace,

  get lifeId() {
    return knownLifeId;
  },

  // True while the player is typing a wish, answering a question or looking at earlier
  // versions, so they cannot play. Suggestions and a working mind do not count.
  get away() {
    return playerAway;
  },

  ensureLifeId: ensureKnownLife,

  async status() {
    const res = await fetch("/api/status", { credentials: "same-origin" });
    if (!res.ok) throw new Error(`Status failed (${res.status})`);
    const st = await res.json();
    if (st && st.life && !knownLifeId) knownLifeId = st.life;
    return st;
  },

  async wish(text, { litter = 1, continueLast = false } = {}) {
    return postJson("/api/wish", {
      text: String(text || ""),
      litter: litter === 3 ? 3 : 1,
      continueLast: Boolean(continueLast),
    });
  },

  async stop(wish = "") { return postJson("/api/wish/stop", { wish }); },
  async answer(wish, text) { return postJson("/api/wish/answer", { wish, text }); },
  async choose(wish, life) { return postJson("/api/choose", { wish, life }); },
  async birth(action) { return postJson("/api/birth", { action }); },

  async getHeldWish() {
    try {
      const res = await fetch("/api/held-wish", { credentials: "same-origin", cache: "no-store" });
      if (res.status === 204) return null;
      if (res.ok) {
        const data = await res.json();
        return data && data.text ? data : null;
      }
      if (res.status !== 404 && res.status !== 405) return null;
    } catch {}
    try {
      const raw = localStorage.getItem(HELD_WISH_FALLBACK_KEY);
      return raw ? JSON.parse(raw) : null;
    } catch { return null; }
  },

  async setHeldWish(text, litter = 1) {
    const body = { text: String(text || ""), litter: litter === 3 ? 3 : 1 };
    try { localStorage.setItem(HELD_WISH_FALLBACK_KEY, JSON.stringify(body)); } catch {}
    try {
      const res = await fetch("/api/held-wish", {
        method: "PUT",
        credentials: "same-origin",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      });
      if (res.ok) { try { localStorage.removeItem(HELD_WISH_FALLBACK_KEY); } catch {} }
    } catch {}
  },

  async clearHeldWish() {
    try { localStorage.removeItem(HELD_WISH_FALLBACK_KEY); } catch {}
    try { await fetch("/api/held-wish", { method: "DELETE", credentials: "same-origin" }); } catch {}
  },

  on(event, fn) {
    ensureEventStream();
    if (!listeners.has(event)) listeners.set(event, new Set());
    listeners.get(event).add(fn);
    return () => { listeners.get(event)?.delete(fn); };
  },

  async lives() {
    const res = await fetch("/api/lives", { credentials: "same-origin", cache: "no-store" });
    if (!res.ok) throw new Error(`Lives failed (${res.status})`);
    return res.json();
  },

  async goTo(life) { return postJson("/api/return", { life }); },

  keep(name, value) {
    const key = String(name || "").trim();
    if (!key) throw new Error("evo.keep requires a non-empty name.");
    const next = { ...extrasStore };
    if (value === undefined) delete next[key];
    else next[key] = JSON.parse(JSON.stringify(value));
    const encoded = encoder.encode(JSON.stringify({ extras: next }));
    if (encoded.byteLength > MAX_EXTRAS_BYTES) {
      throw new Error("evo.keep total size cannot exceed 256 KiB.");
    }
    extrasStore = next;
  },

  kept(name) {
    const key = String(name || "").trim();
    if (!key || !(key in extrasStore)) return undefined;
    return JSON.parse(JSON.stringify(extrasStore[key]));
  },

  cannotOpen(reason) {
    saveBlocked = true;
    cannotOpenReason = String(reason || "This world could not be opened.");
    if (window.parent && window.parent !== window) {
      window.parent.postMessage({ type: "evo:cannot-open", reason: cannotOpenReason }, location.origin);
    }
    if (isTrial) {
      console.error("evo.cannotOpen: " + cannotOpenReason);
    }
  },

  async save(bytesOrJson, options = {}) {
    if (isTrial) return;
    if (saveBlocked) throw new Error(cannotOpenReason || "Save blocked because the world could not be opened.");
    if (!loadResolved) throw new Error("Cannot save before evo.load() has succeeded or confirmed no save exists.");
    const lifeId = await ensureKnownLife();
    if (!lifeId) throw new Error("Cannot save without a known life id.");
    let payload;
    if (bytesOrJson instanceof Uint8Array) payload = bytesOrJson;
    else if (bytesOrJson instanceof ArrayBuffer) payload = new Uint8Array(bytesOrJson);
    else if (typeof bytesOrJson === "string") payload = encoder.encode(bytesOrJson);
    else payload = encoder.encode(JSON.stringify(bytesOrJson));

    const body = packExtrasEnvelope(payload);
    const reqId = options && options.request ? `&request=${encodeURIComponent(options.request)}` : "";
    const epochParam = loadedSaveEpoch > 0 ? `&epoch=${encodeURIComponent(String(loadedSaveEpoch))}` : "";
    const res = await fetch(`/api/save?life=${encodeURIComponent(lifeId)}${reqId}${epochParam}`, {
      method: "PUT",
      credentials: "same-origin",
      headers: { "content-type": "application/octet-stream" },
      body,
    });
    if (res.status === 409) {
      // Stale outgoing page after a restored moment or switch; reload so it cannot play on unsaved.
      if (typeof location !== "undefined" && typeof location.reload === "function") {
        location.reload();
      }
      return;
    }
    if (!res.ok) throw new Error(`Save failed (${res.status})`);
  },

  async load(options = {}) {
    const which = options && options.which === "previous" ? "previous" : "latest";
    const url = which === "previous" ? "/api/save?which=previous" : "/api/save";
    const res = await fetch(url, { credentials: "same-origin", cache: "no-store" });
    const hdrEpoch = Number(res.headers.get("x-evolutio-save-epoch") || 0);
    if (hdrEpoch > 0 && which === "latest") loadedSaveEpoch = hdrEpoch;
    if (res.status === 204 || res.status === 404) {
      if (which === "latest") loadResolved = true;
      return null;
    }
    if (!res.ok) throw new Error(`Load failed (${res.status})`);
    const buf = await res.arrayBuffer();
    if (!buf.byteLength) {
      if (which === "latest") loadResolved = true;
      return null;
    }
    const unpacked = unpackExtrasEnvelope(new Uint8Array(buf));
    loadResolved = true;
    return unpacked;
  },

  onSave(fn) {
    if (typeof fn !== "function") throw new Error("evo.onSave requires a function.");
    if (saveHandler && saveHandler !== fn) {
      throw new Error("evo.onSave accepts only one handler. Store extra data with evo.keep(name, value).");
    }
    ensureEventStream();
    saveHandler = fn;
    return () => { if (saveHandler === fn) saveHandler = null; };
  },

  async *ask(prompt, { system = "" } = {}) {
    const res = await fetch("/api/ask", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ system, prompt }),
    });
    if (!res.ok || !res.body) {
      const msg = await res.text().catch(() => "");
      throw new Error(msg || `Ask failed (${res.status})`);
    }
    const reader = res.body.getReader();
    const dec = new TextDecoder();
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      const chunk = dec.decode(value, { stream: true });
      if (chunk) yield chunk;
    }
    const tail = dec.decode();
    if (tail) yield tail;
  },

  suggest(wishes) {
    const list = Array.isArray(wishes) ? wishes.map(String) : [];
    dispatch("suggest", list);
    if (window.parent && window.parent !== window) {
      window.parent.postMessage({ type: "evo:suggest", wishes: list }, location.origin);
    }
  },

  filter(pair) {
    if (!pair || typeof pair !== "object") return;
    const clean = { field: String(pair.field || ""), specimen: String(pair.specimen || "") };
    dispatch("filter", clean);
    if (window.parent && window.parent !== window) {
      window.parent.postMessage({ type: "evo:filter", filter: clean }, location.origin);
    }
  },

  async openKeeper(page = "minds") {
    return postJson("/api/keeper", { page });
  },

  async ackCoreFallback() {
    await fetch("/api/core-fallback-ack", {
      method: "POST",
      credentials: "same-origin",
    }).catch(() => {});
  },
};

export default evo;
