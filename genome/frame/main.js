// Evolutio frame entry point — coordinates the living game iframe, the coil, the lineage,
// the litter, silent off-screen trials, heartbeats, and smooth transitions across births.
// Safe to change: shortcuts, speed steps, or transition timing.

import { evo } from "/bridge/evo.js";
import { CoilView } from "./coil.js";
import { LineageView } from "./lineage.js";
import { LitterView } from "./litter.js";
import { TrialRunner } from "./trial.js";

const PENDING_WISH_KEY = "evolutio_pending_wish";
const SPEED_STEPS = [
  { value: 0.75, label: "Slow" },
  { value: 1.5, label: "Gentle" },
  { value: 2.5, label: "Normal" },
  { value: 4.0, label: "Brisk" },
  { value: 5.5, label: "Fast" },
];

let activeIframe = document.getElementById("game-frame");
let stagingIframe = document.getElementById("game-staging");
const coilRoot = document.getElementById("coil-root");
const liveRegion = document.getElementById("live-region");
const lineageEl = document.getElementById("lineage-overlay");
const litterEl = document.getElementById("litter-overlay");
const trialHost = document.getElementById("trial-host");

let currentLife = "";
let activeWishId = "";
let lastWishText = "";
let lastWishLitter = 1;
let mindConnected = false;
let mindName = null;
let mode = "window";
let soundMuted = false;
let speedIndex = 2; // 2.5 steps/frame default
let lawsCache = null;
let swapping = false;

// Keep rAF ticking so frame trials always register drawn frames.
function frameTick() {
  requestAnimationFrame(frameTick);
}
requestAnimationFrame(frameTick);

function readPendingWish() {
  try {
    const raw = sessionStorage.getItem(PENDING_WISH_KEY);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function savePendingWish(text, litter) {
  try {
    sessionStorage.setItem(PENDING_WISH_KEY, JSON.stringify({ text, litter }));
  } catch {
    // Ignore storage unavailability.
  }
}

function clearPendingWish() {
  try {
    sessionStorage.removeItem(PENDING_WISH_KEY);
  } catch {
    // Ignore storage unavailability.
  }
}

function applyFilterColors(pair) {
  if (!pair || typeof pair !== "object") return;
  const root = document.documentElement.style;
  if (pair.field) root.setProperty("--field", pair.field);
  if (pair.fieldCenter) root.setProperty("--field-center", pair.fieldCenter);
  else if (pair.field) root.setProperty("--field-center", pair.field);
  if (pair.fieldEdge) root.setProperty("--field-edge", pair.fieldEdge);
  else if (pair.field) root.setProperty("--field-edge", pair.field);
  if (pair.specimen) root.setProperty("--specimen", pair.specimen);
}

async function loadLawsForFilter() {
  try {
    const res = await fetch("/game/laws.json", { cache: "no-store" });
    if (res.ok) lawsCache = await res.json();
  } catch {
    // Keep defaults.
  }
}

function resolveRichPair(pair) {
  if (!pair || !lawsCache) return pair;
  const list = Array.isArray(lawsCache.filters) ? lawsCache.filters : [];
  if (lawsCache.filter && lawsCache.filter.field === pair.field) return lawsCache.filter;
  if (lawsCache.blank && lawsCache.blank.field === pair.field) {
    return {
      field: lawsCache.blank.field,
      fieldCenter: "#F1F5F4",
      fieldEdge: "#D9E2E0",
      specimen: lawsCache.blank.specimen,
    };
  }
  const match = list.find((f) => f && f.field === pair.field);
  return match || pair;
}

function sendToGame(payload) {
  if (activeIframe && activeIframe.contentWindow) {
    activeIframe.contentWindow.postMessage(payload, location.origin);
  }
}

function isLimitError(message) {
  const s = String(message || "").toLowerCase();
  return s.includes("hourly limit") || s.includes("limit of ") || s.includes("429");
}

function isNoMindError(message) {
  const s = String(message || "").toLowerCase();
  return s.includes("no mind is connected");
}

// Cross-fade smoothly into the new version of the game so births feel like the light changing.
function transitionGame(url = `/game/?v=${Date.now()}`) {
  if (!activeIframe || !stagingIframe || swapping) {
    if (activeIframe) activeIframe.src = url;
    return;
  }
  swapping = true;
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const next = stagingIframe;
  const prev = activeIframe;
  let finished = false;

  const finishSwap = () => {
    if (finished) return;
    finished = true;
    next.classList.add("incoming", "active");
    next.removeAttribute("aria-hidden");
    next.removeAttribute("tabindex");

    setTimeout(() => {
      prev.classList.remove("active", "incoming");
      prev.setAttribute("aria-hidden", "true");
      prev.tabIndex = -1;
      prev.src = "about:blank";

      next.id = "game-frame";
      prev.id = "game-staging";
      next.classList.remove("incoming");
      activeIframe = next;
      stagingIframe = prev;
      swapping = false;
      sendToGame({ type: "evo:speed", speed: SPEED_STEPS[speedIndex].value });
      sendToGame({ type: "evo:mute", muted: soundMuted });
    }, reduced ? 120 : 420);
  };

  next.onload = () => setTimeout(finishSwap, reduced ? 20 : 90);
  next.src = url;
  setTimeout(finishSwap, 1600);
}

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
    // Ignore transient errors while reloading.
  }
}

async function boot() {
  // Trial mode for testing candidate frame changes safely.
  if (evo.trial) {
    const match = location.pathname.match(/^\/at\/([^/]+)\/frame\//);
    if (match && activeIframe) {
      activeIframe.src = `/at/${match[1]}/game/`;
    }
    return;
  }

  // Forward optional view/filter/fastForward query params to the game iframe (used by tests and captures).
  if (location.search && activeIframe) {
    activeIframe.src = `/game/${location.search}`;
  }

  const trials = new TrialRunner(trialHost);

  const litter = new LitterView(litterEl, {
    onChoose: async (wishId, candId) => {
      try {
        await evo.choose(wishId, candId);
      } catch (err) {
        litter.close();
        coil.setState("failed", { errorText: err.message });
      }
    },
    onStop: async () => {
      await evo.stop(activeWishId);
      coil.setState("resting");
    },
  });

  const lineage = new LineageView(lineageEl, {
    onSelectLife: async (lifeId) => {
      lineage.close();
      coil.setState("working", { sayText: "Returning to that version..." });
      try {
        await evo.goTo(lifeId);
      } catch (err) {
        coil.setState("failed", { errorText: err.message });
      }
    },
    onClose: () => {
      if (coil.state === "open") {
        coil.setState("resting");
      }
    },
  });

  async function submitWish(text, litterCount = 1) {
    const clean = String(text || "").trim();
    if (!clean) return;
    lastWishText = clean;
    lastWishLitter = litterCount === 3 ? 3 : 1;

    // A wish made on the blank field also wakes the first cell.
    if (coil.stage === "blank") {
      sendToGame({ type: "evo:first-light" });
      coil.setStage("lit");
    }

    // Check current mind connection before submitting so we can keep the player's words safely.
    if (!mindConnected) {
      try {
        const st = await evo.status();
        mindConnected = Boolean(st && st.mind && st.mind.name);
        mindName = mindConnected ? st.mind.name : null;
      } catch {
        // Proceed with cached flag.
      }
    }

    if (!mindConnected) {
      savePendingWish(clean, lastWishLitter);
      coil.setState("no-mind", {
        pendingWishText: clean,
        keeperHint: "",
        errorText: "No mind is connected yet. Your wish is kept and will start as soon as you connect one.",
      });
      return;
    }

    coil.setState("working", {
      sayText: lastWishLitter === 3 ? "Growing three versions of your wish" : "Listening to your wish",
    });
    try {
      const res = await evo.wish(clean, { litter: lastWishLitter });
      activeWishId = res.wish || "";
      clearPendingWish();
    } catch (err) {
      const msg = err && err.message ? err.message : "Could not send that wish.";
      if (isLimitError(msg)) {
        coil.setState("limit", { errorText: msg });
      } else if (isNoMindError(msg)) {
        mindConnected = false;
        savePendingWish(clean, lastWishLitter);
        coil.setState("no-mind", { pendingWishText: clean, errorText: msg });
      } else {
        coil.setState("failed", { errorText: msg });
      }
    }
  }

  async function openKeeper(page) {
    try {
      const res = await evo.openKeeper(page);
      if (!res.opened) {
        const hint =
          page === "limits"
            ? "Open the Keeper link printed in your terminal to change Limits."
            : "Open the Keeper link printed in your terminal to connect a mind.";
        if (coil.state === "no-mind") {
          coil.setState("no-mind", { keeperHint: hint, errorText: hint });
        } else {
          coil.setState("failed", { errorText: hint });
        }
      }
    } catch (err) {
      coil.setState("failed", { errorText: err.message });
    }
  }

  const coil = new CoilView(coilRoot, liveRegion, {
    onOpen: () => {
      coil.setMeta({
        muted: soundMuted,
        speedLabel: SPEED_STEPS[speedIndex].label,
        mindName,
      });
      coil.setState("open");
    },
    onWish: (text, litterCount) => void submitWish(text, litterCount),
    onAnswer: async (text) => {
      coil.setState("working", { sayText: "Continuing with your answer" });
      try {
        await evo.answer(activeWishId, text);
      } catch (err) {
        coil.setState("failed", { errorText: err.message });
      }
    },
    onStop: async () => {
      await evo.stop(activeWishId);
      activeWishId = "";
      coil.setState("resting");
    },
    onDismiss: () => {
      coil.setState(coil.stage === "blank" ? "blank" : "resting");
    },
    onClearPendingWish: () => {
      clearPendingWish();
      coil.setState(coil.stage === "blank" ? "blank" : "resting", { pendingWishText: "" });
    },
    onRetry: () => {
      if (lastWishText) {
        void submitWish(lastWishText, lastWishLitter);
      } else {
        coil.setState("open");
      }
    },
    onOpenLineage: async () => {
      try {
        const lives = await evo.lives();
        lineage.open(lives, currentLife);
      } catch (err) {
        coil.setState("failed", { errorText: err.message });
      }
    },
    onToggleSound: () => {
      soundMuted = !soundMuted;
      sendToGame({ type: "evo:mute", muted: soundMuted });
      coil.setMeta({ muted: soundMuted });
      coil.announce(soundMuted ? "Sound off" : "Sound on");
    },
    onChangeSpeed: (delta) => {
      speedIndex = Math.max(0, Math.min(SPEED_STEPS.length - 1, speedIndex + delta));
      const step = SPEED_STEPS[speedIndex];
      sendToGame({ type: "evo:speed", speed: step.value });
      coil.setMeta({ speedLabel: step.label });
      coil.announce(`World speed: ${step.label}`);
    },
    onOpenKeeper: (page) => void openKeeper(page),
  });

  // Render immediately so frame UI is visible before async fetches finish.
  coil.render();

  async function maybeFlushPendingWish() {
    if (!mindConnected || activeWishId) return;
    const pending = readPendingWish();
    if (!pending || !pending.text) return;
    clearPendingWish();
    await submitWish(pending.text, pending.litter || 1);
  }

  async function refreshStatusFromKernel() {
    try {
      const st = await evo.status();
      if (st.life) currentLife = st.life;
      mode = st.mode || mode;
      const hadMind = mindConnected;
      mindConnected = Boolean(st.mind && st.mind.name);
      mindName = mindConnected ? st.mind.name : null;
      if (mindConnected && !hadMind) {
        void maybeFlushPendingWish();
      }
      return st;
    } catch {
      return null;
    }
  }

  // Wire SSE and bridge events immediately before async calls so no event is ever missed.
  evo.on("say", (ev) => {
    if (!ev || !ev.text) return;
    if (coil.state === "waiting-hidden" && ev.text.toLowerCase().includes("visible")) return;
    if (coil.state !== "asking") {
      coil.setState("working", { sayText: ev.text });
    }
  });

  evo.on("ask", (ev) => {
    if (!ev) return;
    if (ev.wish) activeWishId = ev.wish;
    coil.setState("asking", { questionText: ev.text || "The mind has a question for you." });
  });

  evo.on("trial", (ev) => {
    if (ev && ev.url) {
      trials.run(ev.url);
    }
  });

  evo.on("litter", (ev) => {
    trials.clear();
    if (ev && ev.wish) activeWishId = ev.wish;
    coil.setState("resting");
    litter.open(activeWishId, (ev && ev.candidates) || []);
  });

  evo.on("born", (ev) => {
    trials.clear();
    litter.close();
    activeWishId = "";
    if (ev && ev.life) currentLife = ev.life;
    if (ev && ev.note) coil.announce(ev.note);
    if (ev && ev.reloadFrame) {
      location.reload();
      return;
    }
    coil.setState("resting");
    transitionGame(`/game/?v=${Date.now()}`);
  });

  evo.on("returned", (ev) => {
    trials.clear();
    litter.close();
    lineage.close();
    activeWishId = "";
    if (ev && ev.life) currentLife = ev.life;
    if (ev && ev.reason) {
      coil.setState("failed", { errorText: ev.reason });
    } else {
      coil.setState("resting");
    }
    if (ev && ev.reloadFrame) {
      location.reload();
      return;
    }
    transitionGame(`/game/?v=${Date.now()}`);
  });

  evo.on("hand", (ev) => {
    trials.clear();
    if (ev && ev.ok) {
      if (ev.life) currentLife = ev.life;
      coil.announce("Loaded your file changes.");
      if (ev.reloadFrame) {
        location.reload();
        return;
      }
      coil.setState("resting");
      transitionGame(`/game/?v=${Date.now()}`);
    } else if (ev && ev.reason) {
      coil.setState("failed", { errorText: `Your file change could not load: ${ev.reason}` });
    }
  });

  evo.on("failed", (ev) => {
    trials.clear();
    litter.close();
    activeWishId = "";
    const reason = (ev && ev.reason) || "Could not complete that wish.";
    if (reason === "Stopped.") {
      coil.setState("resting");
    } else if (isLimitError(reason)) {
      coil.setState("limit", { errorText: reason });
    } else if (isNoMindError(reason)) {
      mindConnected = false;
      if (lastWishText) savePendingWish(lastWishText, lastWishLitter);
      coil.setState("no-mind", { pendingWishText: lastWishText, errorText: reason });
    } else {
      coil.setState("failed", { errorText: reason });
    }
  });

  evo.on("status", (ev) => {
    if (!ev || typeof ev !== "object") return;
    if (ev.life) currentLife = ev.life;
    if (ev.saveRequest) {
      sendToGame({ type: "evo:save-request" });
    }
    if (ev.phase === "waiting-visible") {
      coil.setState("waiting-hidden");
    }
    if ("mind" in ev) {
      const wasConnected = mindConnected;
      mindConnected = Boolean(ev.mind && ev.mind.name);
      mindName = mindConnected ? ev.mind.name : null;
      if (mindConnected && !wasConnected) {
        void maybeFlushPendingWish();
      }
    }
  });

  evo.on("suggest", (wishes) => {
    if (!Array.isArray(wishes) || wishes.length === 0) return;
    if (coil.state === "resting" && !lineage.isOpen && !litter.isOpen) {
      coil.setState("stirring", { suggestions: wishes });
      coil.announce(`A turning point arrived. ${wishes.length} wishes suggested.`);
    }
  });

  evo.on("filter", (pair) => {
    applyFilterColors(resolveRichPair(pair));
  });

  // Listen to messages directly from the game iframe (first-light stage transitions and shortcuts).
  window.addEventListener("message", (ev) => {
    if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") return;
    const msg = ev.data;
    if (msg.type === "evo:stage") {
      coil.setStage(msg.stage);
    } else if (msg.type === "evo:game-ready") {
      coil.setStage(msg.lifeStage);
    } else if (msg.type === "evo:toggle-coil") {
      if (lineage.isOpen) {
        lineage.close();
      } else if (coil.state === "resting" || coil.state === "stirring") {
        coil.setState("open");
      } else if (coil.state === "open") {
        coil.setState("resting");
      }
    }
  });

  // Global keyboard shortcuts: Ctrl/Cmd+E toggles the coil; Escape closes overlays/coil.
  window.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === "e") {
      ev.preventDefault();
      if (lineage.isOpen) {
        lineage.close();
      } else if (coil.state === "resting" || coil.state === "stirring") {
        coil.setState("open");
      } else if (coil.state === "open") {
        coil.setState("resting");
      }
    } else if (ev.key === "Escape") {
      if (lineage.isOpen) {
        lineage.close();
      } else if (coil.state === "open" || coil.state === "stirring" || coil.state === "failed" || coil.state === "limit") {
        coil.setState(coil.stage === "blank" ? "blank" : "resting");
      }
    }
  });

  // When returning from Keeper (tab switch or window navigation), re-check mind status.
  window.addEventListener("focus", () => {
    if (!mindConnected && readPendingWish()) {
      void refreshStatusFromKernel();
    }
  });
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible" && !mindConnected && readPendingWish()) {
      void refreshStatusFromKernel();
    }
  });

  // Clean test/verification inspection hook.
  window.__evolutioFrame = {
    get coilState() { return coil.state; },
    get stage() { return coil.stage; },
    get currentLife() { return currentLife; },
    get mindConnected() { return mindConnected; },
    setCoilStateForTest(state, data) { coil.setState(state, data); },
    openLineageWithLives(lives, curId) { lineage.open(lives, curId || currentLife); },
    closeLineage() { lineage.close(); },
    openLitterForTest(wishId, candidates) { litter.open(wishId, candidates); },
    closeLitter() { litter.close(); },
  };

  await loadLawsForFilter();
  const status = await refreshStatusFromKernel();

  if (status && status.wish) {
    activeWishId = status.wish.id || "";
    if (status.wish.phase === "choosing" && Array.isArray(status.wish.candidates) && status.wish.candidates.length) {
      litter.open(activeWishId, status.wish.candidates);
    } else if (status.wish.phase === "asking" && status.wish.ask) {
      coil.setState("asking", { questionText: status.wish.ask });
    } else if (status.wish.phase === "waiting-visible") {
      coil.setState("waiting-hidden");
    } else if (status.wish.phase) {
      coil.setState("working", { sayText: "Carrying out your wish" });
    }
  } else {
    const pending = readPendingWish();
    if (pending && pending.text) {
      if (mindConnected) {
        void maybeFlushPendingWish();
      } else {
        coil.setState("no-mind", { pendingWishText: pending.text });
      }
    }
  }

  await sendHeartbeat();
  setInterval(sendHeartbeat, 2000);
}

boot();
