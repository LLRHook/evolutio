// Evolutio frame entry point — a short table of contents wiring the game stage,
// single-window lock, coil, lineage tree, litter dishes, silent trials, wish flow,
// self-protection checks, heartbeats, and global shortcuts.
// Safe to change: keyboard shortcuts or simulation speed presets.

import { evo } from "/bridge/evo.js";
import { CoilView } from "./coil.js";
import { LineageView } from "./lineage.js";
import { LitterView } from "./litter.js";
import { TrialRunner } from "./trial.js";
import { StageTransitions } from "./transitions.js";
import { WishFlow } from "./wish-flow.js";
import { WindowLock } from "./window-lock.js";

const SPEED_STEPS = [
  { value: 0.75, label: "Slow" },
  { value: 1.5, label: "Gentle" },
  { value: 2.5, label: "Normal" },
  { value: 4.0, label: "Brisk" },
  { value: 5.5, label: "Fast" },
];

// Keep rAF ticking so frame trials always register drawn frames.
function frameTick() { requestAnimationFrame(frameTick); }
requestAnimationFrame(frameTick);

function closestSpeedIndex(val) {
  let best = 2, bestDiff = Infinity;
  for (let i = 0; i < SPEED_STEPS.length; i++) {
    const d = Math.abs(SPEED_STEPS[i].value - val);
    if (d < bestDiff) { bestDiff = d; best = i; }
  }
  return best;
}

async function boot() {
  let soundMuted = false;
  let speedIndex = 2; // 2.5 -> 150 steps/sec default

  let toggleCoil = () => {};
  let handleEscape = () => {};
  const stage = new StageTransitions({
    onToggleCoil: () => toggleCoil(),
    onEscape: () => handleEscape(),
    onType: (ev) => coil.typeFirst(ev),
  });

  if (evo.trial) {
    const match = location.pathname.match(/^\/at\/([^/]+)\/frame\//);
    if (match && stage.active) stage.active.src = `/at/${match[1]}/game/`;
    return;
  }

  const gameUrl = location.search ? `/game/${location.search}` : "/game/";
  const coilRoot = document.getElementById("coil-root");
  const liveRegion = document.getElementById("live-region");

  const publishFrameSpace = () => {
    if (!coilRoot) return;
    const rect = coilRoot.getBoundingClientRect();
    const bottom = rect.height > 0 ? Math.ceil(window.innerHeight - rect.top + 14) : 84;
    stage.sendToGame({ type: "evo:frame-space", bottom });
  };

  const syncGamePrefs = () => {
    stage.sendToGame({ type: "evo:speed", speed: SPEED_STEPS[speedIndex].value });
    stage.sendToGame({ type: "evo:mute", muted: soundMuted });
    stage.tellAway();
    publishFrameSpace();
  };

  const trials = new TrialRunner(document.getElementById("trial-host"));

  const litter = new LitterView(document.getElementById("litter-overlay"), {
    onChoose: async (wishId, candId) => {
      try { await evo.choose(wishId, candId); }
      catch (err) { litter.close(); coil.setState("failed", { errorText: err.message }); }
    },
    onStop: async () => {
      coil.setState("resting");
      await evo.stop(flow.activeWishId);
    },
  });

  const lineage = new LineageView(document.getElementById("lineage-overlay"), {
    onSelectLife: async (lifeId) => {
      lineage.close();
      coil.setState("working", { sayText: "Returning to that version..." });
      try { await evo.goTo(lifeId); }
      catch (err) { coil.setState("failed", { errorText: err.message }); }
    },
    onClose: () => {
      coilRoot.inert = false;
      coilRoot.removeAttribute("aria-hidden");
      if (coil.state === "open") coil.setState("resting");
      stage.setGameInert(playerIsAway());
    },
  });

  const coil = new CoilView(coilRoot, liveRegion, {
    onOpen: () => {
      coil.setMeta({ muted: soundMuted, speedLabel: SPEED_STEPS[speedIndex].label, mindName: flow.mindName });
      coil.setState("open");
    },
    onWish: (text, litterCount) => void flow.submitWish(text, litterCount),
    onAnswer: async (text) => {
      coil.setState("working", { sayText: "Continuing with your answer" });
      try { await evo.answer(flow.activeWishId, text); }
      catch (err) { coil.setState("failed", { errorText: err.message }); }
    },
    onStop: async () => {
      await evo.stop(flow.activeWishId);
      flow.activeWishId = "";
      coil.setState("resting");
    },
    onBirthRetry: () => void flow.resolveHeldBirth("retry"),
    onBirthProceed: () => void flow.resolveHeldBirth("proceed"),
    onDismiss: () => coil.setState(coil.stage === "blank" ? "blank" : "resting"),
    onClearPendingWish: () => void flow.clearPending(),
    onRetry: () => {
      if (flow.lastWishText) void flow.retryLastWish();
      else coil.setState("open");
    },
    onOpenLineage: async () => {
      try {
        const lives = await evo.lives();
        lineage.open(lives, flow.currentLife);
        stage.setGameInert(true);
        coilRoot.inert = true;
        coilRoot.setAttribute("aria-hidden", "true");
      } catch (err) {
        coilRoot.inert = false;
        coilRoot.removeAttribute("aria-hidden");
        stage.setGameInert(false);
        coil.setState("failed", { errorText: err.message });
      }
    },
    onToggleSound: () => {
      soundMuted = !soundMuted;
      syncGamePrefs();
      coil.setMeta({ muted: soundMuted });
      coil.announce(soundMuted ? "Sound off" : "Sound on");
    },
    onChangeSpeed: (delta) => {
      speedIndex = Math.max(0, Math.min(SPEED_STEPS.length - 1, speedIndex + delta));
      syncGamePrefs();
      coil.setMeta({ speedLabel: SPEED_STEPS[speedIndex].label });
      coil.announce(`World speed: ${SPEED_STEPS[speedIndex].label}`);
    },
    onOpenKeeper: (page) => void flow.openKeeper(page),
    onLayoutChange: () => requestAnimationFrame(publishFrameSpace),
    onCoilActiveChange: (isModal, isBusy) => {
      stage.setGameInert(playerIsAway());
      stage.sendToGame({ type: "evo:coil-active", active: Boolean(isBusy || isModal) });
    },
  });

  // Typing a wish, answering, looking at earlier versions, or choosing between three dishes.
  const playerIsAway = () => coil.isModal || lineage.isOpen || litter.isOpen;

  if (coilRoot && typeof ResizeObserver !== "undefined") {
    new ResizeObserver(publishFrameSpace).observe(coilRoot);
  }
  window.addEventListener("resize", publishFrameSpace);

  const flow = new WishFlow({ coil, lineage, litter, trials, stage, onGameSettled: syncGamePrefs });
  flow.wireEvents();
  coil.render();

  toggleCoil = () => {
    if (lineage.isOpen) lineage.close();
    else if (coil.state === "blank") {
      coil.setMeta({ muted: soundMuted, speedLabel: SPEED_STEPS[speedIndex].label, mindName: flow.mindName });
      coil.setState("open");
    } else if (coil.state === "resting" || coil.state === "stirring" || coil.state === "no-mind") {
      coil.setMeta({ muted: soundMuted, speedLabel: SPEED_STEPS[speedIndex].label, mindName: flow.mindName });
      coil.setState("open");
    } else if (coil.state === "open") {
      coil.setState(coil.stage === "blank" ? "blank" : "resting");
    }
  };

  handleEscape = () => {
    if (lineage.isOpen) lineage.close();
    else if (["open", "stirring", "failed", "limit", "no-mind"].includes(coil.state)) {
      coil.setState(coil.stage === "blank" ? "blank" : "resting");
    }
  };

  // Accept game messages ONLY from the currently active game iframe (S7).
  window.addEventListener("message", (ev) => {
    if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") return;
    if (!stage.active || ev.source !== stage.active.contentWindow) return;
    if (ev.data.type === "evo:stage") coil.setStage(ev.data.stage);
    else if (ev.data.type === "evo:game-ready") {
      if (coil.stage === "lit" && ev.data.lifeStage === "blank") {
        stage.sendToGame({ type: "evo:first-light" });
      } else {
        coil.setStage(ev.data.lifeStage);
      }
      publishFrameSpace();
    } else if (ev.data.type === "evo:prefs-sync") {
      if (typeof ev.data.muted === "boolean") soundMuted = ev.data.muted;
      if (Number.isFinite(ev.data.speedLevel)) speedIndex = closestSpeedIndex(ev.data.speedLevel);
      coil.setMeta({ muted: soundMuted, speedLabel: SPEED_STEPS[speedIndex].label });
    } else if (ev.data.type === "evo:toggle-coil") toggleCoil();
    else if (ev.data.type === "evo:escape") handleEscape();
  });

  window.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === "e") {
      ev.preventDefault();
      toggleCoil();
    } else if (ev.key === "Escape") {
      handleEscape();
    } else if (coil.typeFirst(ev)) {
      ev.preventDefault();
    }
  });

  // Frame self-check: restore #coil-root if a hostile script removes or hides it (S6).
  setInterval(() => {
    if (!coilRoot.isConnected) {
      document.body.appendChild(coilRoot);
      coil.render();
    }
    if (coil.stage !== "dividing" && getComputedStyle(coilRoot).display === "none") {
      coilRoot.style.display = "";
      coil.render();
    }
  }, 1500);

  const recheckIfPending = () => { if (!flow.mindConnected) void flow.refreshStatus(); };
  window.addEventListener("focus", recheckIfPending);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") recheckIfPending();
  });

  // Going back from Keeper can bring this page out of the browser's memory with a game that was
  // already taken down. Load it anew.
  window.addEventListener("pageshow", (ev) => { if (ev.persisted) location.reload(); });

  const windowLock = new WindowLock(document.getElementById("window-lock-overlay"), {
    onActivate: () => {
      if (stage.active && stage.active.getAttribute("src") !== gameUrl) {
        stage.active.src = gameUrl;
      }
      stage.setGameInert(playerIsAway());
    },
    onPauseForYield: async () => {
      stage.sendToGame({ type: "evo:save-request" });
      await new Promise((r) => setTimeout(r, 400));
      if (stage.active) stage.active.src = "about:blank";
      stage.setGameInert(true);
    },
    onYielded: () => {
      if (stage.active) stage.active.src = "about:blank";
      stage.setGameInert(true);
    },
  });

  window.__evolutioFrame = {
    get coilState() { return coil.state; },
    get stage() { return coil.stage; },
    get currentLife() { return flow.currentLife; },
    get mindConnected() { return flow.mindConnected; },
    get windowActive() { return windowLock.active; },
    setCoilStateForTest(state, data) { coil.setState(state, data); },
    openLineageWithLives(lives, curId) {
      stage.setGameInert(true);
      coilRoot.inert = true;
      coilRoot.setAttribute("aria-hidden", "true");
      lineage.open(lives, curId || flow.currentLife);
    },
    closeLineage() { lineage.close(); },
    openLitterForTest(wishId, candidates) { litter.open(wishId, candidates); },
    closeLitter() { litter.close(); },
    swapStageForTest(url) { stage.swapTo(url, syncGamePrefs); },
    showWindowLockForTest(msg) { windowLock.showOverlay(msg || "This world is already open in another window."); },
    hideWindowLockForTest() { windowLock.hideOverlay(); },
  };

  await stage.loadLaws();
  await flow.recoverAfterBoot();
  if (flow.mode === "serve") {
    await windowLock.start();
  } else {
    windowLock.active = true;
    if (stage.active && stage.active.getAttribute("src") !== gameUrl) {
      stage.active.src = gameUrl;
    }
    stage.setGameInert(playerIsAway());
  }

  const sendHeartbeat = () =>
    fetch("/api/alive", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ life: flow.currentLife }),
    }).catch(() => {});

  await sendHeartbeat();
  setInterval(sendHeartbeat, 2000);
}

boot();
