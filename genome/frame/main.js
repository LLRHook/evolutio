// Evolutio frame entry point — a short table of contents wiring the game stage,
// coil, lineage tree, litter dishes, silent trials, wish flow, heartbeats, and shortcuts.
// Safe to change: keyboard shortcuts or simulation speed presets.

import { evo } from "/bridge/evo.js";
import { CoilView } from "./coil.js";
import { LineageView } from "./lineage.js";
import { LitterView } from "./litter.js";
import { TrialRunner } from "./trial.js";
import { StageTransitions } from "./transitions.js";
import { WishFlow } from "./wish-flow.js";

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

async function boot() {
  const stage = new StageTransitions();

  if (evo.trial) {
    const match = location.pathname.match(/^\/at\/([^/]+)\/frame\//);
    if (match && stage.active) stage.active.src = `/at/${match[1]}/game/`;
    return;
  }

  if (location.search && stage.active) {
    stage.active.src = `/game/${location.search}`;
  }

  let soundMuted = false;
  let speedIndex = 2; // 2.5 steps/frame default

  const coilRoot = document.getElementById("coil-root");
  const publishFrameSpace = () => {
    if (!coilRoot) return;
    const rect = coilRoot.getBoundingClientRect();
    const bottom = rect.height > 0 ? Math.ceil(window.innerHeight - rect.top + 14) : 84;
    stage.sendToGame({ type: "evo:frame-space", bottom });
  };

  const syncGamePrefs = () => {
    stage.sendToGame({ type: "evo:speed", speed: SPEED_STEPS[speedIndex].value });
    stage.sendToGame({ type: "evo:mute", muted: soundMuted });
    publishFrameSpace();
  };

  const trials = new TrialRunner(document.getElementById("trial-host"));

  const litter = new LitterView(document.getElementById("litter-overlay"), {
    onChoose: async (wishId, candId) => {
      try { await evo.choose(wishId, candId); }
      catch (err) { litter.close(); coil.setState("failed", { errorText: err.message }); }
    },
    onStop: async () => {
      await evo.stop(flow.activeWishId);
      coil.setState("resting");
    },
  });

  const lineage = new LineageView(document.getElementById("lineage-overlay"), {
    onSelectLife: async (lifeId) => {
      lineage.close();
      coil.setState("working", { sayText: "Returning to that version..." });
      try { await evo.goTo(lifeId); }
      catch (err) { coil.setState("failed", { errorText: err.message }); }
    },
    onClose: () => { if (coil.state === "open") coil.setState("resting"); },
  });

  const coil = new CoilView(
    document.getElementById("coil-root"),
    document.getElementById("live-region"),
    {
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
      onDismiss: () => coil.setState(coil.stage === "blank" ? "blank" : "resting"),
      onClearPendingWish: () => flow.clearPending(),
      onRetry: () => {
        if (flow.lastWishText) void flow.submitWish(flow.lastWishText, flow.lastWishLitter);
        else coil.setState("open");
      },
      onOpenLineage: async () => {
        try { lineage.open(await evo.lives(), flow.currentLife); }
        catch (err) { coil.setState("failed", { errorText: err.message }); }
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
    },
  );

  if (coilRoot && typeof ResizeObserver !== "undefined") {
    new ResizeObserver(publishFrameSpace).observe(coilRoot);
  }
  window.addEventListener("resize", publishFrameSpace);

  const flow = new WishFlow({ coil, lineage, litter, trials, stage, onGameSettled: syncGamePrefs });
  flow.wireEvents();
  coil.render();

  const toggleCoil = () => {
    if (lineage.isOpen) lineage.close();
    else if (coil.state === "resting" || coil.state === "stirring") coil.setState("open");
    else if (coil.state === "open") coil.setState("resting");
  };

  window.addEventListener("message", (ev) => {
    if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") return;
    if (ev.data.type === "evo:stage") coil.setStage(ev.data.stage);
    else if (ev.data.type === "evo:game-ready") {
      coil.setStage(ev.data.lifeStage);
      publishFrameSpace();
    } else if (ev.data.type === "evo:toggle-coil") toggleCoil();
  });

  window.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === "e") {
      ev.preventDefault();
      toggleCoil();
    } else if (ev.key === "Escape") {
      if (lineage.isOpen) lineage.close();
      else if (["open", "stirring", "failed", "limit"].includes(coil.state)) {
        coil.setState(coil.stage === "blank" ? "blank" : "resting");
      }
    }
  });

  const recheckIfPending = () => { if (!flow.mindConnected) void flow.refreshStatus(); };
  window.addEventListener("focus", recheckIfPending);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") recheckIfPending();
  });

  window.__evolutioFrame = {
    get coilState() { return coil.state; },
    get stage() { return coil.stage; },
    get currentLife() { return flow.currentLife; },
    get mindConnected() { return flow.mindConnected; },
    setCoilStateForTest(state, data) { coil.setState(state, data); },
    openLineageWithLives(lives, curId) { lineage.open(lives, curId || flow.currentLife); },
    closeLineage() { lineage.close(); },
    openLitterForTest(wishId, candidates) { litter.open(wishId, candidates); },
    closeLitter() { litter.close(); },
  };

  await stage.loadLaws();
  await flow.recoverAfterBoot();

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
