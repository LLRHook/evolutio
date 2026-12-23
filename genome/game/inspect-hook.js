// Read-only / verification inspection handle (`window.__evolutioGame`) for automated tests
// and captures. Keeps `main.js` focused as a short table of contents.
// Safe to change: expose additional read-only stats for tests or debugging.

export function attachGameInspectHook({
  world,
  camera,
  canvas,
  renderer,
  rules,
  firstLight,
  activeFilter,
  turningPoints,
  hints,
  hud,
  getState,
  onFastForwardReveal,
  onFollowIndex,
}) {
  window.__evolutioGame = {
    get time() { return world.time; },
    get creatures() { return world.creatures.count; },
    get creatureIds() { return Array.from(world.creatures.id); },
    get followedId() { return getState().followedId; },
    get stage() { return firstLight.stage; },
    get zoom() { return camera.zoom; },
    get speed() { return getState().speedLevel; },
    get muted() { return getState().muted; },
    get seed() { return getState().seed; },
    get lastStepMs() { return getState().lastStepMs; },
    get stepScale() { return getState().stepBudgetScale; },
    get rendererInfo() { return renderer.getRendererInfo(); },
    get laws() { return world.laws(); },
    get activeRules() { return rules.filter((r) => !r.disabled).map((r) => r.name); },
    get disabledRules() { return rules.filter((r) => r.disabled).map((r) => r.name); },
    get turningPointsState() { return turningPoints ? turningPoints.exportState() : { seen: [], queue: [] }; },
    get hintsDone() { return hints ? hints.exportDone() : []; },
    get frameBottomPx() {
      return parseInt(getComputedStyle(document.documentElement).getPropertyValue("--evo-frame-bottom"), 10) || 0;
    },

    killAll() {
      for (let i = world.creatures.count - 1; i >= 0; i--) world.kill(i);
      world.step(1);
      world.events();
      return world.creatures.count;
    },

    showHintForTest(key, text) {
      if (hints) hints.showText(key, text);
    },

    showCannotOpenForTest(reason) {
      if (hud) hud.showCannotOpen(reason);
    },

    visibleCreatureCount() {
      const b = camera.visibleBounds(0);
      const cxs = world.creatures.x, cys = world.creatures.y;
      let n = 0;
      for (let i = 0; i < cxs.length; i++) {
        if (cxs[i] >= b.minX && cxs[i] <= b.maxX && cys[i] >= b.minY && cys[i] <= b.maxY) n++;
      }
      return n;
    },

    fastForward(steps, { observeTurningPoints = false } = {}) {
      const n = Math.max(0, Math.min(250_000, Math.trunc(Number(steps) || 0)));
      if (n <= 0) return;
      world.step(n);
      const evs = world.events();
      if (!firstLight.done && world.creatures.count > 1) {
        firstLight.done = true;
        firstLight.divisionStarted = true;
        firstLight.light = 1;
        onFastForwardReveal(activeFilter);
      }
      if (observeTurningPoints && turningPoints) {
        turningPoints.observe(evs, world, performance.now(), firstLight.done, true);
      }
    },

    setTurningPointDelaysForTest(initialMs, cooldownMs) {
      if (!turningPoints) return;
      turningPoints.initialDelayMs = Number(initialMs) || 0;
      turningPoints.cooldownMs = Number(cooldownMs) || 0;
    },

    followFirst() {
      if (world.creatures.count > 0) onFollowIndex(0);
    },

    followMostComplex() {
      const n = world.creatures.count;
      if (!n) return;
      let best = 0, bestScore = -1;
      for (let i = 0; i < n; i++) {
        if (world.creatures.segmentCount[i] > bestScore) {
          bestScore = world.creatures.segmentCount[i];
          best = i;
        }
      }
      onFollowIndex(best);
    },

    capturePortraitDataUrl() {
      const cw = canvas.width, ch = canvas.height;
      if (!cw || !ch) return null;
      const side = Math.max(120, Math.round(Math.min(cw, ch) * 0.64));
      const out = document.createElement("canvas");
      out.width = 240;
      out.height = 240;
      out.getContext("2d").drawImage(
        canvas,
        Math.floor((cw - side) * 0.5),
        Math.floor((ch - side) * 0.5),
        side,
        side,
        0,
        0,
        240,
        240,
      );
      return out.toDataURL("image/png");
    },
  };
}
