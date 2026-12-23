// Evolutio game entry point — a short table of contents for the living world.
// Wires: Vita (simulation), Renderer (shaders + body geometry + water effects), Camera,
// Input, GameHud (goals/scores/creature note), FirstLightController, TurningPoints, Sound, Rules, Save.
// Safe to change: simulation speed, startup flow, or swap in an entirely different game/genre.

import { evo } from "/bridge/evo.js";
import { Vita } from "./vita.js";
import { WorldRenderer } from "./renderer.js";
import { Camera } from "./camera.js";
import { bindWorldInput } from "./input.js";
import { describeCreature } from "./creature-info.js";
import { GameHud } from "./hud.js";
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

function postToFrame(payload) {
  if (window.parent && window.parent !== window) {
    window.parent.postMessage(payload, location.origin);
  }
}

async function boot() {
  const laws = await loadLaws();
  const blankPalette = resolveBlank(laws);
  const activeFilter = resolveFilter(laws, params.get("filter") || "");
  const { world, savedMeta, ffSteps } = await createOrRestoreWorld(Vita, evo, laws, params);

  const worldLaws = world.laws();
  const worldW = worldLaws.world_width || 1400;
  const worldH = worldLaws.world_height || 900;

  const renderer = new WorldRenderer(canvas, { trial: evo.trial });
  renderer.setPalette(activeFilter, blankPalette);

  const camera = new Camera(worldW, worldH);
  camera.reducedMotion = reducedMotionQuery.matches;
  camera.resize(window.innerWidth, window.innerHeight);

  const hud = new GameHud();
  const sound = new Soundscape();
  const rules = await loadRules();
  const turningPoints = new TurningPoints(savedMeta && savedMeta.seenTurningPoints);

  const holdView = params.get("view") || "";
  const initiallyLit = Boolean(
    ffSteps > 0 || (savedMeta && savedMeta.firstLightDone) || world.creatures.count > 1 || world.time > 40,
  );
  if (holdView === "first" && world.creatures.count < 2) {
    world.step(40);
    world.events();
  }
  const firstLight = new FirstLightController({ initiallyLit, holdView });

  let speedLevel = savedMeta && Number.isFinite(savedMeta.speedLevel) ? savedMeta.speedLevel : 2.5;
  let adaptiveScale = 1.0, smoothFrameMs = 16.6, stepAccumulator = 0, followedId = null, lastInfoRefreshMs = 0, lamp = null, lampStrength = 0;

  // Initial palette & framing.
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
    } else if (!camera.restore(savedMeta && savedMeta.camera)) {
      camera.frameWorld(true, world);
    }
  }
  postToFrame({ type: "evo:stage", stage: firstLight.stage });

  const findCreatureById = (id) => {
    const ids = world.creatures.id;
    for (let i = 0; i < ids.length; i++) if (ids[i] === id) return i;
    return -1;
  };

  function showCreatureNote(index) {
    const info = world.inspect(index);
    if (!info) return clearFollow();
    const stepsPerSec = Math.max(30, speedLevel * adaptiveScale * 60);
    hud.showCreature(describeCreature(info, world.species(), world.time, stepsPerSec));
  }

  function clearFollow() {
    followedId = null;
    camera.unfollow();
    hud.hideCreature();
  }

  function buildSaveBytes() {
    return encodeWorldSave(world.snapshot(), {
      version: 1,
      firstLightDone: firstLight.done,
      speedLevel,
      filterName: activeFilter.name,
      seenTurningPoints: turningPoints.exportSeen(),
      camera: firstLight.done ? camera.serialize() : null,
    });
  }

  const saveSoon = () => {
    if (!evo.trial && firstLight.done && !holdView) {
      void evo.save(buildSaveBytes()).catch(() => {});
    }
  };

  evo.onSave(() => buildSaveBytes());
  if (!evo.trial) {
    setInterval(saveSoon, 25_000);
    window.addEventListener("pagehide", () => {
      saveSoon();
      renderer.destroy();
    });
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") saveSoon();
    });
  } else {
    window.addEventListener("pagehide", () => renderer.destroy());
  }

  window.addEventListener("message", (ev) => {
    if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") return;
    if (ev.data.type === "evo:first-light") { sound.unlock(); firstLight.triggerDivision(postToFrame); }
    else if (ev.data.type === "evo:speed") speedLevel = Math.max(0.5, Math.min(6, Number(ev.data.speed) || 2.5));
    else if (ev.data.type === "evo:mute") sound.setMuted(Boolean(ev.data.muted));
    else if (ev.data.type === "evo:follow-clear") clearFollow();
  });

  hud.onClearFollow(clearFollow);

  bindWorldInput(canvas, {
    camera,
    onGesture: () => sound.unlock(),
    onFirstTouch: () => firstLight.triggerDivision(postToFrame),
    onFeed: (wx, wy) => {
      world.feed(wx, wy, 1.4);
      renderer.addEffect("feed", wx, wy, performance.now());
      sound.playFeed();
      if (followedId !== null) clearFollow();
    },
    onStir: (wx, wy, dx, dy) => world.stir(wx, wy, dx * 0.45, dy * 0.45),
    onLamp: (nextLamp) => { lamp = nextLamp; },
    onPick: (wx, wy) => {
      let idx = world.pick(wx, wy);
      if (idx < 0) {
        let best = Math.max(18 / camera.zoom, 12);
        const cxs = world.creatures.x, cys = world.creatures.y;
        for (let i = 0; i < cxs.length; i++) {
          const d = Math.hypot(cxs[i] - wx, cys[i] - wy);
          if (d < best) { best = d; idx = i; }
        }
      }
      if (idx < 0) return false;
      followedId = world.creatures.id[idx];
      camera.follow(followedId, world.creatures.x[idx], world.creatures.y[idx]);
      showCreatureNote(idx);
      lastInfoRefreshMs = performance.now();
      return true;
    },
    onClearFollow: clearFollow,
  });

  window.addEventListener("resize", () => {
    camera.resize(window.innerWidth, window.innerHeight);
    renderer.resize(window.innerWidth, window.innerHeight);
    if (!firstLight.done && world.segments.length >= 3) {
      camera.focusFirstCell(world.segments[0], world.segments[1], world.segments[2], true);
    }
  });
  reducedMotionQuery.addEventListener("change", (ev) => { camera.reducedMotion = ev.matches; });

  attachGameInspectHook({
    world, camera, canvas, renderer, rules, firstLight, activeFilter,
    getState: () => ({ followedId, speedLevel, muted: sound.isMuted() }),
    onFastForwardReveal: (filter) => {
      applyPaletteToDocument(filter, false);
      camera.frameWorld(true, world);
      postToFrame({ type: "evo:stage", stage: "lit" });
    },
    onFollowIndex: (idx) => {
      followedId = world.creatures.id[idx];
      camera.follow(followedId, world.creatures.x[idx], world.creatures.y[idx]);
      showCreatureNote(idx);
    },
  });

  postToFrame({ type: "evo:game-ready", lifeStage: firstLight.stage });

  let lastMs = performance.now();
  let trialFrameNum = 0;
  function tick(nowMs) {
    const dtMs = Math.max(1, Math.min(100, nowMs - lastMs));
    lastMs = nowMs;
    smoothFrameMs = smoothFrameMs * 0.9 + dtMs * 0.1;
    if (evo.trial && ++trialFrameNum > 3 && trialFrameNum % 6 !== 0) { requestAnimationFrame(tick); return; }

    adaptiveScale = smoothFrameMs > 24 ? Math.max(0.28, adaptiveScale * 0.96)
      : smoothFrameMs < 19 ? Math.min(1.0, adaptiveScale * 1.02) : adaptiveScale;

    if (lamp && lamp.active) { lampStrength = Math.min(1, lampStrength + dtMs * 0.005); world.feed(lamp.x, lamp.y, 0.06); }
    else lampStrength = Math.max(0, lampStrength - dtMs * 0.006);

    let stepsToRun = 0;
    if (holdView === "blank" || holdView === "first" || !firstLight.divisionStarted) stepsToRun = 0;
    else if (!firstLight.done) stepsToRun = 4;
    else if (evo.trial) stepsToRun = 1;
    else {
      stepAccumulator += speedLevel * adaptiveScale;
      stepsToRun = Math.min(6, Math.floor(stepAccumulator));
      stepAccumulator -= stepsToRun;
    }

    for (let s = 0; s < stepsToRun; s++) {
      world.step(1);
      stepRules(rules, world, {
        nowMs,
        hud,
        camera,
        effects: renderer.effects,
        firstLightDone: firstLight.done && !holdView,
        isTrial: evo.trial,
        onSporeWake: () => sound.playFirstLight(),
      });
    }

    const revealFirstLight = () => {
      applyPaletteToDocument(activeFilter, false);
      sound.playFirstLight();
      camera.frameWorld(false, world);
      setTimeout(saveSoon, 400);
    };

    const events = world.events();
    for (const ev of events) {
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

    turningPoints.observe(events, world, nowMs, firstLight.done);
    const light = firstLight.updateLight(nowMs, camera.reducedMotion, postToFrame);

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
      } else {
        clearFollow();
        camera.update(dtMs * 0.001, null);
      }
    } else {
      if (firstLight.done && !holdView) camera.updateAutoDrift(world, events, nowMs, dtMs * 0.001);
      camera.update(dtMs * 0.001, null);
    }

    renderer.render(world, camera, {
      nowMs,
      light,
      reducedMotion: camera.reducedMotion,
      lamp: lampStrength > 0.001 && lamp ? { x: lamp.x, y: lamp.y, active: true, strength: lampStrength } : null,
      followMarker,
    });
    firstLight.maybeCapturePortrait(nowMs, world, renderer);
    requestAnimationFrame(tick);
  }

  requestAnimationFrame(tick);
}

boot().catch((err) => console.error("Evolutio game failed to start:", err));
