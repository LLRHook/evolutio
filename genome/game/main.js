// Evolutio game entry point — a short table of contents for the living world.
// Wires: Vita (simulation), Renderer, Camera, Input, GameHud, QuietHints, FirstLightController,
// TurningPoints, Sound, Rules, and Save (with "A world is never lost" guards and evo.keep extras).
// Safe to change: simulation speed, startup flow, or swap in an entirely different game/genre.

import { evo } from "/bridge/evo.js";
import { Vita } from "./vita.js";
import { WorldRenderer } from "./renderer.js";
import { Camera } from "./camera.js";
import { bindWorldInput } from "./input.js";
import { describeCreature } from "./creature-info.js";
import { GameHud } from "./hud.js";
import { QuietHints } from "./hints.js";
import { FirstLightController } from "./first-light.js";
import { TurningPoints } from "./turning-points.js";
import { Soundscape } from "./sound.js";
import { loadRules, stepRules } from "./rules.js";
import { createOrRestoreWorld, encodeWorldSave, loadLaws } from "./save.js";
import { applyPaletteToDocument, resolveBlank, resolveFilter } from "./palette.js";
import { attachGameInspectHook } from "./inspect-hook.js";

const canvas = document.getElementById("field");
const reducedMotionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
const params = new URLSearchParams(location.search);

// Watching a world needs no pause. Set this to true once the player has a body, a score or
// anything else to lose: the world then holds still while they type a wish (evo.away).
const HOLD_WHILE_AWAY = false;

function postToFrame(payload) {
  if (window.parent && window.parent !== window) {
    window.parent.postMessage(payload, location.origin);
  }
}

async function boot() {
  const hud = new GameHud();
  const laws = await loadLaws();
  const blankPalette = resolveBlank(laws);
  const activeFilter = resolveFilter(laws, params.get("filter") || "");

  const loaded = await createOrRestoreWorld(Vita, evo, laws, params);
  if (loaded.failed) {
    applyPaletteToDocument(activeFilter, false);
    evo.cannotOpen(loaded.reason);
    hud.showCannotOpen(loaded.reason, {
      onRetry: () => location.reload(),
      onRecovery: () => void evo.openKeeper("recovery"),
    });
    postToFrame({ type: "evo:stage", stage: "lit" });
    return;
  }

  const { world, savedMeta, ffSteps, recoveredFromPrevious } = loaded;
  const kept = evo.kept("game") || {};
  const meta = { ...(savedMeta || {}), ...(kept && typeof kept === "object" ? kept : {}) };
  const worldSeed = meta.seed || 1;

  const worldLaws = world.laws();
  const worldW = worldLaws.world_width || 1400;
  const worldH = worldLaws.world_height || 900;

  const renderer = new WorldRenderer(canvas, { trial: evo.trial });
  renderer.setPalette(activeFilter, blankPalette);

  const camera = new Camera(worldW, worldH);
  camera.reducedMotion = reducedMotionQuery.matches;
  camera.resize(window.innerWidth, window.innerHeight);

  const sound = new Soundscape();
  if (meta.muted) sound.setMuted(true);

  const rules = await loadRules();
  const turningPoints = new TurningPoints(meta.turningPoints || meta.seenTurningPoints);
  const hints = new QuietHints(document.getElementById("hint-line"), meta.hints);
  const lifeId = evo.trial ? "" : await evo.ensureLifeId();

  const holdView = params.get("view") || "";
  const initiallyLit = Boolean(
    ffSteps > 0 || meta.firstLightDone || world.creatures.count > 1 || world.time > 40,
  );
  if (holdView === "first" && world.creatures.count < 2) {
    world.step(40);
    world.events();
  }
  const firstLight = new FirstLightController({ initiallyLit, holdView, lifeId });

  let speedLevel = Number.isFinite(meta.speedLevel) ? meta.speedLevel : 2.5;
  let stepBudgetScale = 1.0, lastStepMs = 0, smoothStepsPerSec = speedLevel * 60, stepAccumulator = 0;
  let coilActive = false;
  let followedId = null, lastInfoRefreshMs = 0, lamp = null, lampStrength = 0;

  const isCompactLens = () => Math.min(window.innerWidth, window.innerHeight) <= 360;

  if (!firstLight.done) {
    applyPaletteToDocument(blankPalette, true);
    const segs = world.segments;
    camera.focusFirstCell(segs[0] ?? worldW * 0.5, segs[1] ?? worldH * 0.5, segs[2] ?? 7, true);
  } else {
    applyPaletteToDocument(activeFilter, false);
    if (holdView === "first") {
      const segs = world.segments;
      camera.focusFirstCell(segs[0] ?? worldW * 0.5, segs[1] ?? worldH * 0.5, 7, true);
      camera.tzoom *= 0.88;
      camera.zoom = camera.tzoom;
    } else if (isCompactLens()) {
      camera.frameCluster(world, 8, true);
    } else if (!camera.restore(meta.camera)) {
      camera.frameWorld(true, world);
    }
  }
  if (recoveredFromPrevious) {
    hud.setStatusText("Opened your previous save", "The latest save was damaged, so the one before it was restored.");
    setTimeout(() => hud.setStatusText("", ""), 7000);
  }
  postToFrame({ type: "evo:stage", stage: firstLight.stage });
  postToFrame({ type: "evo:prefs-sync", muted: sound.isMuted(), speedLevel });

  const findCreatureById = (id) => {
    const ids = world.creatures.id;
    for (let i = 0; i < ids.length; i++) if (ids[i] === id) return i;
    return -1;
  };

  function showCreatureNote(index) {
    const info = world.inspect(index);
    if (!info) return clearFollow();
    const stepsPerSec = Math.max(15, smoothStepsPerSec);
    hud.showCreature(describeCreature(info, world.species(), world.time, stepsPerSec));
  }

  function clearFollow() {
    followedId = null;
    camera.unfollow();
    hud.hideCreature();
  }

  function followIndex(idx) {
    followedId = world.creatures.id[idx];
    camera.follow(followedId, world.creatures.x[idx], world.creatures.y[idx]);
    hints.markDone("meet");
    showCreatureNote(idx);
    lastInfoRefreshMs = performance.now();
  }

  function pickNearestTo(wx, wy, maxDist = Infinity) {
    let best = maxDist, idx = -1;
    const cxs = world.creatures.x, cys = world.creatures.y;
    for (let i = 0; i < cxs.length; i++) {
      const d = Math.hypot(cxs[i] - wx, cys[i] - wy);
      if (d < best) { best = d; idx = i; }
    }
    return idx;
  }

  function buildSaveBytes() {
    const gameExtras = {
      version: 2,
      seed: worldSeed,
      firstLightDone: firstLight.done,
      speedLevel,
      muted: sound.isMuted(),
      filterName: activeFilter.name,
      turningPoints: turningPoints.exportState(),
      hints: hints.exportDone(),
      camera: firstLight.done ? camera.serialize() : null,
    };
    try { evo.keep("game", gameExtras); } catch {}
    return encodeWorldSave(world.snapshot(), {
      version: 2,
      seed: worldSeed,
      firstLightDone: firstLight.done,
      speedLevel,
      filterName: activeFilter.name,
    });
  }

  const saveSoon = () => {
    if (!evo.trial && firstLight.done && !holdView) {
      void evo.save(buildSaveBytes()).catch(() => {});
    }
  };

  const handleRuleError = (name) => {
    hud.setStatusText(`A rule (“${name}”) was paused`, "It ran into an error, so it was switched off to keep the world moving.");
    setTimeout(() => hud.setStatusText("", ""), 9000);
    evo.suggest([`Mend the "${name}" rule so it runs without errors`]);
  };

  evo.onSave(() => buildSaveBytes());
  if (!evo.trial) {
    setInterval(saveSoon, 25_000);
    window.addEventListener("pagehide", () => { saveSoon(); renderer.destroy(); });
    document.addEventListener("visibilitychange", () => { if (document.visibilityState === "hidden") saveSoon(); });
  } else {
    window.addEventListener("pagehide", () => renderer.destroy());
  }

  window.addEventListener("message", (ev) => {
    if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") return;
    if (ev.data.type === "evo:first-light") { sound.unlock(); hints.markDone("touch-cell"); firstLight.triggerDivision(postToFrame); }
    else if (ev.data.type === "evo:speed") {
      speedLevel = Math.max(0.5, Math.min(6, Number(ev.data.speed) || 2.5));
      smoothStepsPerSec = speedLevel * 60;
    }
    else if (ev.data.type === "evo:mute") sound.setMuted(Boolean(ev.data.muted));
    else if (ev.data.type === "evo:follow-clear") clearFollow();
    else if (ev.data.type === "evo:coil-active") {
      coilActive = Boolean(ev.data.active);
      hints.setSuppressed(coilActive);
    }
  });

  hud.onClearFollow(clearFollow);

  bindWorldInput(canvas, {
    camera,
    onGesture: () => sound.unlock(),
    onActivity: () => hints.noteActivity(),
    onFirstTouch: () => {
      const started = firstLight.triggerDivision(postToFrame);
      if (started) hints.markDone("touch-cell");
      return started;
    },
    onFeed: (wx, wy) => {
      world.feed(wx, wy, 1.4);
      renderer.addEffect("feed", wx, wy, performance.now());
      sound.playFeed();
      hints.markDone("feed");
      if (followedId !== null) clearFollow();
    },
    onStir: (wx, wy, dx, dy) => {
      world.stir(wx, wy, dx * 0.45, dy * 0.45);
      hints.markDone("stir");
    },
    onLamp: (nextLamp) => {
      lamp = nextLamp;
      if (nextLamp && nextLamp.active) hints.markDone("light");
    },
    onPick: (wx, wy) => {
      let idx = world.pick(wx, wy);
      if (idx < 0) idx = pickNearestTo(wx, wy, Math.max(18 / camera.zoom, 12));
      if (idx < 0) return false;
      followIndex(idx);
      return true;
    },
    onPickNearest: () => {
      const idx = pickNearestTo(camera.x, camera.y);
      if (idx >= 0) followIndex(idx);
    },
    onClearFollow: clearFollow,
    isFollowing: () => followedId !== null,
  });

  window.addEventListener("resize", () => {
    camera.resize(window.innerWidth, window.innerHeight);
    renderer.resize(window.innerWidth, window.innerHeight);
    if (!firstLight.done && world.segments.length >= 3) {
      camera.focusFirstCell(world.segments[0], world.segments[1], world.segments[2], true);
    } else if (firstLight.done && !camera.userControlled && isCompactLens()) {
      camera.frameCluster(world, 8, true);
    }
  });
  reducedMotionQuery.addEventListener("change", (ev) => { camera.reducedMotion = ev.matches; });

  attachGameInspectHook({
    world, camera, canvas, renderer, rules, firstLight, activeFilter, turningPoints, hints, hud,
    getState: () => ({ followedId, speedLevel, muted: sound.isMuted(), seed: worldSeed, lastStepMs, stepBudgetScale }),
    onFastForwardReveal: (filter) => {
      applyPaletteToDocument(filter, false);
      camera.frameWorld(true, world);
      postToFrame({ type: "evo:stage", stage: "lit" });
    },
    onFollowIndex: followIndex,
  });

  postToFrame({ type: "evo:game-ready", lifeStage: firstLight.stage });

  let lastMs = performance.now();
  let trialFrameNum = 0;
  function tick(nowMs) {
    // Always schedule the next frame first so no late error can freeze the loop.
    requestAnimationFrame(tick);

    const dtMs = Math.max(1, Math.min(100, nowMs - lastMs));
    lastMs = nowMs;
    if (evo.probeTrial && ++trialFrameNum > 3 && trialFrameNum % 6 !== 0) return;

    if (lamp && lamp.active) { lampStrength = Math.min(1, lampStrength + dtMs * 0.005); world.feed(lamp.x, lamp.y, 0.06); }
    else lampStrength = Math.max(0, lampStrength - dtMs * 0.006);

    const targetStepsPerSec = speedLevel * 60;
    // Budget ONLY the time spent stepping (~8 ms at 60 Hz, up to 40% of frame interval, capped at 16 ms).
    // A slow display (30 Hz) or slow graphics must never throttle a fast simulation.
    const stepBudgetMs = Math.min(16, Math.max(8, dtMs * 0.4));
    const maxStepsPerFrame = Math.min(16, Math.max(6, Math.ceil((dtMs * 0.001) * targetStepsPerSec) + 2));

    let stepsToRun = 0;
    if (HOLD_WHILE_AWAY && evo.away) stepsToRun = 0;
    else if (holdView === "blank" || holdView === "first" || !firstLight.divisionStarted) stepsToRun = 0;
    else if (!firstLight.done) stepsToRun = Math.min(8, Math.max(1, Math.round((dtMs / 16.67) * 4)));
    else if (evo.probeTrial) stepsToRun = 1;
    else {
      stepAccumulator += (dtMs * 0.001) * targetStepsPerSec * stepBudgetScale;
      stepsToRun = Math.min(maxStepsPerFrame, Math.floor(stepAccumulator));
    }

    const frameEvents = [];
    const stepStartMs = performance.now();
    let stepsRan = 0;
    let hitStepBudget = false;
    for (let s = 0; s < stepsToRun; s++) {
      if (s > 0 && performance.now() - stepStartMs >= stepBudgetMs) {
        hitStepBudget = true;
        break;
      }
      world.step(1);
      stepsRan++;
      const stepEvents = world.events();
      if (stepEvents.length) frameEvents.push(...stepEvents);
      stepRules(rules, world, {
        nowMs, hud, camera, events: stepEvents,
        effects: renderer.effects,
        firstLightDone: firstLight.done && !holdView,
        isTrial: evo.trial,
        onSporeWake: () => sound.playFirstLight(),
        onRuleError: handleRuleError,
      });
    }
    lastStepMs = performance.now() - stepStartMs;

    if (firstLight.done && !evo.probeTrial && holdView !== "blank" && holdView !== "first") {
      if (hitStepBudget) {
        // Drop unspent catch-up backlog so heavy worlds slow smoothly instead of spiraling.
        stepAccumulator = 0;
      } else {
        stepAccumulator = Math.min(4, Math.max(0, stepAccumulator - stepsRan));
      }
      if (stepsRan > 0) {
        if (hitStepBudget || lastStepMs > stepBudgetMs * 0.9) {
          stepBudgetScale = Math.max(0.15, stepBudgetScale * 0.9);
        } else if (lastStepMs < stepBudgetMs * 0.55) {
          stepBudgetScale = Math.min(1.0, stepBudgetScale * 1.05);
        }
      }
      const instStepsPerSec = (stepsRan / dtMs) * 1000;
      smoothStepsPerSec = smoothStepsPerSec * 0.9 + instStepsPerSec * 0.1;
    }

    const revealFirstLight = () => {
      applyPaletteToDocument(activeFilter, false);
      sound.playFirstLight();
      camera.frameWorld(false, world);
      setTimeout(saveSoon, 400);
    };

    for (const ev of frameEvents) {
      if (!ev) continue;
      if (ev.type === "birth") {
        if (!firstLight.done) firstLight.onDivided(nowMs, { onReveal: revealFirstLight });
        else { renderer.addEffect("birth", ev.x, ev.y, nowMs); sound.playBirth(ev.species); }
      } else if (ev.type === "death") { renderer.addEffect("death", ev.x, ev.y, nowMs); sound.playDeath(); }
      else if (ev.type === "kill") renderer.addEffect("kill", ev.x, ev.y, nowMs);
      else if (ev.type === "new_species") { renderer.addEffect("species", ev.x, ev.y, nowMs); sound.playNewSpecies(); }
    }
    if (firstLight.divisionStarted && !firstLight.done && world.creatures.count >= 2) {
      firstLight.onDivided(nowMs, { onReveal: revealFirstLight });
    }

    turningPoints.observe(frameEvents, world, nowMs, firstLight.done, coilActive);
    const light = firstLight.updateLight(nowMs, camera.reducedMotion, postToFrame);
    hints.update(nowMs, { firstLightDone: firstLight.done, following: followedId !== null });

    let followMarker = null;
    if (followedId !== null) {
      const idx = findCreatureById(followedId);
      if (idx >= 0) {
        const fx = world.creatures.x[idx], fy = world.creatures.y[idx];
        camera.update(dtMs * 0.001, { x: fx, y: fy });
        const segIdx = world.creatures.firstSegment[idx] * 10;
        const r = world.segments.length > segIdx + 2 ? world.segments[segIdx + 2] : 8;
        followMarker = { active: true, x: fx, y: fy, radiusPx: Math.max(18, r * camera.zoom * 1.9) };
        if (nowMs - lastInfoRefreshMs > 1200) { lastInfoRefreshMs = nowMs; showCreatureNote(idx); }
      } else { clearFollow(); camera.update(dtMs * 0.001, null); }
    } else {
      if (firstLight.done && !holdView) camera.updateAutoDrift(world, frameEvents, nowMs, dtMs * 0.001);
      camera.update(dtMs * 0.001, null);
    }

    renderer.render(world, camera, {
      nowMs, light, reducedMotion: camera.reducedMotion,
      lamp: lampStrength > 0.001 && lamp ? { x: lamp.x, y: lamp.y, active: true, strength: lampStrength } : null,
      followMarker,
    });
    firstLight.maybeCapturePortrait(nowMs, world, renderer);
  }

  requestAnimationFrame(tick);
}

boot().catch((err) => {
  console.error("Evolutio game failed to start:", err);
  if (evo.trial) throw err;
});
