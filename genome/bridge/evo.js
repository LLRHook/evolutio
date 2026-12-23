// Evolutio bridge: the small library game and frame use to talk to the kernel.

const isTrial =
  location.pathname.startsWith("/at/") ||
  new URLSearchParams(location.search).has("trialId");

const listeners = new Map();
const saveHandlers = new Set();
const frameSpace = { bottom: 96 };
let eventSource = null;
let knownLifeId = "";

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

async function ensureKnownLife() {
  if (knownLifeId) return knownLifeId;
  const res = await fetch("/api/status", { credentials: "same-origin" });
  if (res.ok) {
    const st = await res.json();
    if (st && st.life) knownLifeId = st.life;
  }
  return knownLifeId;
}

if (!isTrial) {
  void ensureKnownLife();
}

function ensureEventStream() {
  if (eventSource || isTrial) return;
  eventSource = new EventSource("/api/events", { withCredentials: true });
  const names = [
    "status",
    "say",
    "action",
    "trial",
    "litter",
    "born",
    "stillborn",
    "ask",
    "failed",
    "returned",
    "hand",
  ];
  for (const name of names) {
    eventSource.addEventListener(name, (ev) => {
      let data = null;
      try {
        data = ev.data ? JSON.parse(ev.data) : null;
      } catch {
        data = ev.data;
      }
      if (data && typeof data === "object") {
        if (name === "status" && data.life && !knownLifeId) {
          knownLifeId = data.life;
        }
        if (name === "status" && data.saveRequest) {
          void runSaveHandlers();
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
    try {
      fn(data);
    } catch (err) {
      console.error("evo listener error:", err);
    }
  }
}

async function runSaveHandlers() {
  if (isTrial) return;
  for (const fn of Array.from(saveHandlers)) {
    try {
      const value = await fn();
      if (value !== undefined && value !== null) {
        await evo.save(value);
      }
    } catch (err) {
      console.error("evo onSave error:", err);
    }
  }
}

window.addEventListener("message", (ev) => {
  if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") {
    return;
  }
  if (ev.data.type === "evo:save-request") {
    void runSaveHandlers();
  } else if (ev.data.type === "evo:suggest") {
    dispatch("suggest", ev.data.wishes);
  } else if (ev.data.type === "evo:filter") {
    dispatch("filter", ev.data.filter);
  } else if (ev.data.type === "evo:frame-space") {
    applyFrameSpace(ev.data.bottom);
  }
});

async function postJson(path, body) {
  const res = await fetch(path, {
    method: "POST",
    credentials: "same-origin",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  const text = await res.text();
  let data = {};
  try {
    data = text ? JSON.parse(text) : {};
  } catch {
    data = { raw: text };
  }
  if (!res.ok) {
    throw new Error(data.error || `Request failed (${res.status})`);
  }
  return data;
}

export const evo = {
  trial: isTrial,
  frameSpace,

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

  async stop(wish = "") {
    return postJson("/api/wish/stop", { wish });
  },

  async answer(wish, text) {
    return postJson("/api/wish/answer", { wish, text });
  },

  async choose(wish, life) {
    return postJson("/api/choose", { wish, life });
  },

  on(event, fn) {
    ensureEventStream();
    if (!listeners.has(event)) listeners.set(event, new Set());
    listeners.get(event).add(fn);
    return () => {
      const set = listeners.get(event);
      if (set) set.delete(fn);
    };
  },

  async lives() {
    const res = await fetch("/api/lives", { credentials: "same-origin" });
    if (!res.ok) throw new Error(`Lives failed (${res.status})`);
    return res.json();
  },

  async goTo(life) {
    return postJson("/api/return", { life });
  },

  async save(bytesOrJson) {
    if (isTrial) return;
    const lifeId = await ensureKnownLife();
    if (!lifeId) return;
    let payload;
    if (bytesOrJson instanceof Uint8Array) {
      payload = bytesOrJson;
    } else if (bytesOrJson instanceof ArrayBuffer) {
      payload = new Uint8Array(bytesOrJson);
    } else if (typeof bytesOrJson === "string") {
      payload = new TextEncoder().encode(bytesOrJson);
    } else {
      payload = new TextEncoder().encode(JSON.stringify(bytesOrJson));
    }
    const res = await fetch(`/api/save?life=${encodeURIComponent(lifeId)}`, {
      method: "PUT",
      credentials: "same-origin",
      headers: { "content-type": "application/octet-stream" },
      body: payload,
    });
    if (!res.ok) throw new Error(`Save failed (${res.status})`);
  },

  async load() {
    const res = await fetch("/api/save", { credentials: "same-origin" });
    if (res.status === 204 || res.status === 404) return null;
    if (!res.ok) throw new Error(`Load failed (${res.status})`);
    const buf = await res.arrayBuffer();
    return buf.byteLength ? new Uint8Array(buf) : null;
  },

  onSave(fn) {
    ensureEventStream();
    saveHandlers.add(fn);
    return () => saveHandlers.delete(fn);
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
    const decoder = new TextDecoder();
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      const chunk = decoder.decode(value, { stream: true });
      if (chunk) yield chunk;
    }
    const tail = decoder.decode();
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
};

export default evo;
