import { evo } from "/bridge/evo.js";

const gameFrame = document.getElementById("game-frame");
const sayLine = document.getElementById("say-line");
const form = document.getElementById("bar");
const wishInput = document.getElementById("wish-input");
const litterBtn = document.getElementById("litter-btn");
const stopBtn = document.getElementById("stop-btn");
const keeperBtn = document.getElementById("keeper-btn");
const litterOverlay = document.getElementById("litter-overlay");
const trialHost = document.getElementById("trial-host");

let currentLife = "";
let activeWish = "";

// Keep rAF ticking so frame trials always register drawn frames.
function frameTick() {
  requestAnimationFrame(frameTick);
}
requestAnimationFrame(frameTick);

async function sendHeartbeat() {
  if (evo.trial) return;
  try {
    await fetch("/api/alive", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ life: currentLife }),
    });
  } catch {
    // Ignore transient network errors during reload.
  }
}

function reloadGame() {
  if (!gameFrame) return;
  gameFrame.src = `/game/?v=${Date.now()}`;
}

function runTrialIframe(url) {
  if (!trialHost) return;
  trialHost.innerHTML = "";
  const iframe = document.createElement("iframe");
  iframe.src = url;
  trialHost.appendChild(iframe);
}

function clearTrialIframes() {
  if (trialHost) trialHost.innerHTML = "";
}

async function submitWish(litter) {
  const text = wishInput.value.trim();
  if (!text) return;
  sayLine.textContent = "Listening...";
  try {
    const res = await evo.wish(text, { litter });
    activeWish = res.wish;
    wishInput.value = "";
  } catch (err) {
    sayLine.textContent = err.message;
  }
}

function renderLitter(wishId, candidates) {
  clearTrialIframes();
  litterOverlay.innerHTML = "";
  litterOverlay.classList.add("open");
  for (const cand of candidates || []) {
    const box = document.createElement("div");
    box.className = "dish";
    const iframe = document.createElement("iframe");
    iframe.src = cand.url;
    const title = document.createElement("div");
    title.textContent = cand.title || cand.id;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.textContent = "Choose";
    btn.addEventListener("click", async () => {
      litterOverlay.classList.remove("open");
      litterOverlay.innerHTML = "";
      await evo.choose(wishId, cand.id);
    });
    box.append(iframe, title, btn);
    litterOverlay.appendChild(box);
  }
}

async function boot() {
  if (evo.trial) {
    const match = location.pathname.match(/^\/at\/([^/]+)\/frame\//);
    if (match && gameFrame) {
      gameFrame.src = `/at/${match[1]}/game/`;
    }
    return;
  }

  // Wire listeners and SSE immediately before any async network call so clicks never drop during reload.
  evo.on("say", (ev) => {
    if (ev && ev.text) sayLine.textContent = ev.text;
  });

  evo.on("trial", (ev) => {
    if (ev && ev.url) {
      runTrialIframe(ev.url);
    }
  });

  evo.on("litter", (ev) => {
    renderLitter(ev.wish, ev.candidates || []);
  });

  evo.on("born", (ev) => {
    clearTrialIframes();
    litterOverlay.classList.remove("open");
    activeWish = "";
    if (ev && ev.life) currentLife = ev.life;
    if (ev && ev.note) sayLine.textContent = ev.note;
    if (ev && ev.reloadFrame) {
      location.reload();
    } else {
      reloadGame();
    }
  });

  evo.on("returned", (ev) => {
    clearTrialIframes();
    if (ev && ev.life) currentLife = ev.life;
    if (ev && ev.reason) sayLine.textContent = ev.reason;
    if (ev && ev.reloadFrame) {
      location.reload();
    } else {
      reloadGame();
    }
  });

  evo.on("hand", (ev) => {
    clearTrialIframes();
    if (ev && ev.ok) {
      currentLife = ev.life || currentLife;
      sayLine.textContent = "Loaded your file changes.";
      if (ev.reloadFrame) {
        location.reload();
      } else {
        reloadGame();
      }
    } else if (ev && ev.reason) {
      sayLine.textContent = `Hand edit could not load: ${ev.reason}`;
    }
  });

  evo.on("failed", (ev) => {
    clearTrialIframes();
    activeWish = "";
    sayLine.textContent = (ev && ev.reason) || "Could not complete that wish.";
  });

  evo.on("status", (ev) => {
    if (ev && ev.saveRequest && gameFrame && gameFrame.contentWindow) {
      gameFrame.contentWindow.postMessage({ type: "evo:save-request" }, location.origin);
    }
  });

  evo.on("filter", (pair) => {
    if (pair && pair.field) document.documentElement.style.setProperty("--field", pair.field);
    if (pair && pair.specimen) document.documentElement.style.setProperty("--ink", pair.specimen);
  });

  form.addEventListener("submit", (e) => {
    e.preventDefault();
    void submitWish(1);
  });

  litterBtn.addEventListener("click", () => {
    void submitWish(3);
  });

  stopBtn.addEventListener("click", async () => {
    await evo.stop(activeWish);
  });

  keeperBtn.addEventListener("click", async () => {
    const res = await evo.openKeeper("minds");
    if (!res.opened) {
      sayLine.textContent = "Open the Keeper link printed in your terminal.";
    }
  });

  try {
    const status = await evo.status();
    currentLife = status.life || "";
    if (status.wish) {
      activeWish = status.wish.id || "";
      if (status.wish.phase === "choosing" && Array.isArray(status.wish.candidates) && status.wish.candidates.length) {
        renderLitter(activeWish, status.wish.candidates);
      } else if (status.wish.phase === "asking" && status.wish.ask) {
        sayLine.textContent = status.wish.ask;
      }
    }
  } catch {
    // Status fetch failed; heartbeat will still run.
  }

  await sendHeartbeat();
  setInterval(sendHeartbeat, 2000);
}

boot();
