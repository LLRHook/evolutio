// Evolutio game entry point — reads like a table of contents for the living world.
// Coordinates Vita (simulation), Renderer (Rheinberg WebGL2), Camera, Input, Creature Note,
// Turning Points, Sound, Rules, and Save/Restore across wishes.
// Safe to change: default speed, first-light timing, or swap in a new simulation/genre.

import { evo } from "/bridge/evo.js";
import { Vita } from "./vita.js";
import { WorldRenderer } from "./renderer.js";
import { Camera } from "./camera.js";
import { bindWorldInput } from "./input.js";
import { describeCreature } from "./creature-info.js";
import { TurningPoints } from "./turning-points.js";
import { Soundscape } from "./sound.js";
import { loadRules, stepRules } from "./rules.js";
import { decodeWorldSave, encodeWorldSave } from "./save.js";
import { applyPaletteToDocument, resolveBlank, resolveFilter } from "./palette.js";

const canvas = document.getElementById("field");
const noteEl = document.getElementById("creature-note");
const noteNameEl = document.getElementById("creature-name");
const noteBodyEl = document.getElementById("creature-body");
const noteCloseBtn = document.getElementById("creature-close");

const reducedMotionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
const params = new URLSearchParams(location.search);

function postToFrame(payload) {
  if (window.parent && window.parent !== window) {
    window.parent.postMessage(payload, location.origin);
  }
}

function easeOutCubic(t) {
  const c = Math.max(0, Math.min(1, t));
  return 1 - Math.pow(1 - c, 3);
}

async function loadLaws() {
  try {
    const res = await fetch("./laws.json", { cache: "no-store" });
    if (res.ok) return await res.json();
  } catch {
    // Fall back to Vita defaults.
  }
  return {};
}

async function boot() {
  const laws = await loadLaws();
  const blankPalette = resolveBlank(laws);
  const filterOverride = params.get("filter") || "";
  const activeFilter = resolveFilter(laws, filterOverride);

  // Restore saved world if present, otherwise start from the founding cell at first light.
  let world = null;
  let savedMeta = null;
  try {
    const savedBytes = await evo.load();
    if (savedBytes && savedBytes.byteLength > 0) {
      const decoded = decodeWorldSave(savedBytes);
      if (decoded && decoded.snapshot) {
        world = await Vita.restore(decoded.snapshot, laws);
        savedMeta = decoded.meta || {};
      }
    }
  } catch {
    world = null;
  }

  const seedParam = Number(params.get("seed"));
  const initialSeed = Number.isFinite(seedParam) && seedParam > 0 ? seedParam : 1;
  if (!world) {
    world = await Vita.create({ seed: initialSeed, laws });
  }

  // Optional fast-forward query param used by verification scripts and captures.
  const ffSteps = Math.max(0, Math.min(250_000, Math.trunc(Number(params.get("fastForward")) || 0)));
  if (ffSteps > 0) {
    world.step(ffSteps);
    world.events();
  }

  const worldLaws = world.laws();
  const worldW = worldLaws.world_width || 1400;
  const worldH = worldLaws.world_height || 900;

  const renderer = new WorldRenderer(canvas, { trial: evo.trial });
  renderer.setPalette(activeFilter, blankPalette);

  const camera = new Camera(worldW, worldH);
  camera.reducedMotion = reducedMotionQuery.matches;
  camera.resize(window.innerWidth, window.innerHeight);

  const sound = new Soundscape();
  const rules = await loadRules();
  const turningPoints = new TurningPoints(savedMeta && savedMeta.seenTurningPoints);

  // Determine first-light stage: returning players go straight to their living world.
  let firstLightDone = Boolean(
    ffSteps > 0 ||
      (savedMeta && savedMeta.firstLightDone) ||
      world.creatures.count > 1 ||
      world.time > 40,
  );
  let divisionStarted = firstLightDone;
  let firstLightStartMs = firstLightDone ? -10000 : 0;
  let firstLightNotifiedLit = firstLightDone;
  let light = firstLightDone ? 1 : 0;

  // Optional view override for deterministic visual verification.
  const holdView = params.get("view") || "";
  if (holdView === "blank") {
    firstLightDone = false;
    divisionStarted = false;
    light = 0;
  } else if (holdView === "first") {
    if (world.creatures.count < 2) {
      world.step(40);
      world.events();
    }
    firstLightDone = true;
    divisionStarted = true;
    light = 0.62;
  }

  let speedLevel = (savedMeta && Number.isFinite(savedMeta.speedLevel)) ? savedMeta.speedLevel : 2.5;
  let adaptiveScale = 1.0;
  let smoothFrameMs = 16.6;
  let stepAccumulator = 0;
  let followedId = null;
  let lastInfoRefreshMs = 0;
  let lamp = null;
  let lampStrength = 0;

  if (!firstLightDone) {
    applyPaletteToDocument(blankPalette, true);
    const segs = world.segments;
    const cx = segs.length >= 3 ? segs[0] : worldW * 0.5;
    const cy = segs.length >= 3 ? segs[1] : worldH * 0.5;
    const cr = segs.length >= 3 ? segs[2] : 7;
    camera.focusFirstCell(cx, cy, cr, true);
    postToFrame({ type: "evo:stage", stage: "blank" });
  } else {
    applyPaletteToDocument(activeFilter, false);
    if (holdView === "first") {
      const segs = world.segments;
      const cx = segs.length >= 3 ? segs[0] : worldW * 0.5;
      const cy = segs.length >= 3 ? segs[1] : worldH * 0.5;
      camera.focusFirstCell(cx, cy, 7, true);
      camera.tzoom *= 0.88;
      camera.zoom = camera.tzoom;
      postToFrame({ type: "evo:stage", stage: "dividing" });
    } else if (savedMeta && savedMeta.camera) {
      camera.restore(savedMeta.camera);
      postToFrame({ type: "evo:stage", stage: "lit" });
    } else {
      camera.frameWorld(true);
      postToFrame({ type: "evo:stage", stage: "lit" });
    }
  }

  function findCreatureIndexById(id) {
    if (id == null) return -1;
    const ids = world.creatures.id;
    for (let i = 0; i < ids.length; i++) {
      if (ids[i] === id) return i;
    }
    return -1;
  }

  function showCreatureNote(index) {
    const info = world.inspect(index);
    if (!info) {
      clearFollow();
      return;
    }
    const stepsPerSec = Math.max(30, speedLevel * adaptiveScale * 60);
    const desc = describeCreature(info, world.species(), world.time, stepsPerSec);
    if (!desc) return;
    noteNameEl.textContent = desc.name;
    noteBodyEl.textContent = desc.body;
    noteEl.classList.add("visible");
    noteEl.setAttribute("aria-hidden", "false");
  }

  function clearFollow() {
    followedId = null;
    camera.unfollow();
    noteEl.classList.remove("visible");
    noteEl.setAttribute("aria-hidden", "true");
  }

  function triggerFirstDivision() {
    if (divisionStarted || holdView === "blank") return false;
    divisionStarted = true;
    sound.unlock();
    postToFrame({ type: "evo:stage", stage: "dividing" });
    return true;
  }

  function buildSaveBytes() {
    const meta = {
      version: 1,
      firstLightDone,
      speedLevel,
      filterName: activeFilter.name,
      seenTurningPoints: turningPoints.exportSeen(),
      camera: firstLightDone ? camera.serialize() : null,
    };
    return encodeWorldSave(world.snapshot(), meta);
  }

  evo.onSave(() => buildSaveBytes());

  function saveSoon() {
    if (evo.trial || !firstLightDone || holdView) return;
    void evo.save(buildSaveBytes()).catch(() => {});
  }

  if (!evo.trial) {
    setInterval(saveSoon, 25_000);
    window.addEventListener("pagehide", saveSoon);
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") saveSoon();
    });
  }

  // Receive controls from the frame (first-light wish, speed, sound, reduced motion).
  window.addEventListener("message", (ev) => {
    if (ev.origin !== location.origin || !ev.data || typeof ev.data !== "object") return;
    const msg = ev.data;
    if (msg.type === "evo:first-light") {
      triggerFirstDivision();
    } else if (msg.type === "evo:speed") {
      speedLevel = Math.max(0.5, Math.min(6, Number(msg.speed) || 2.5));
    } else if (msg.type === "evo:mute") {
      sound.setMuted(Boolean(msg.muted));
    } else if (msg.type === "evo:follow-clear") {
      clearFollow();
    }
  });

  noteCloseBtn.addEventListener("click", clearFollow);

  bindWorldInput(canvas, {
    camera,
    onGesture: () => sound.unlock(),
    onFirstTouch: () => {
      if (!divisionStarted) {
        triggerFirstDivision();
        return true;
      }
      return false;
    },
    onFeed: (wx, wy) => {
      world.feed(wx, wy, 1.4);
      renderer.addEffect("feed", wx, wy, performance.now());
      sound.playFeed();
      if (followedId !== null) clearFollow();
    },
    onStir: (wx, wy, dx, dy) => {
      world.stir(wx, wy, dx * 0.45, dy * 0.45);
    },
    onLamp: (nextLamp) => {
      lamp = nextLamp;
    },
    onPick: (wx, wy) => {
      let idx = world.pick(wx, wy);
      // Forgiving touch radius in screen pixels so small creatures are easy to tap.
      if (idx < 0) {
        const maxDist = Math.max(18 / camera.zoom, 12);
        const cxs = world.creatures.x;
        const cys = world.creatures.y;
        let bestDist = maxDist;
        for (let i = 0; i < cxs.length; i++) {
          const d = Math.hypot(cxs[i] - wx, cys[i] - wy);
          if (d < bestDist) {
            bestDist = d;
            idx = i;
          }
        }
      }
      if (idx < 0) return false;
      const cid = world.creatures.id[idx];
      followedId = cid;
      camera.follow(cid, world.creatures.x[idx], world.creatures.y[idx]);
      showCreatureNote(idx);
      lastInfoRefreshMs = performance.now();
      return true;
    },
    onClearFollow: clearFollow,
  });

  window.addEventListener("resize", () => {
    camera.resize(window.innerWidth, window.innerHeight);
    renderer.resize(window.innerWidth, window.innerHeight);
    if (!firstLightDone) {
      const segs = world.segments;
      if (segs.length >= 3) camera.focusFirstCell(segs[0], segs[1], segs[2], true);
    }
  });

  reducedMotionQuery.addEventListener("change", (ev) => {
    camera.reducedMotion = ev.matches;
  });

  // Expose a clean read-only inspection hook for automated tests and benchmarks.
  window.__evolutioGame = {
    get time() { return world.time; },
    get creatures() { return world.creatures.count; },
    get creatureIds() { return Array.from(world.creatures.id); },
    get followedId() { return followedId; },
    get stage() { return firstLightDone ? "lit" : divisionStarted ? "dividing" : "blank"; },
    get speed() { return speedLevel; },
    get muted() { return sound.isMuted(); },
    get rendererInfo() { return renderer.getRendererInfo(); },
    get laws() { return world.laws(); },
    get activeRules() { return rules.map((r) => r.name); },
    fastForward(steps) {
      const n = Math.max(0, Math.min(250_000, Math.trunc(Number(steps) || 0)));
      if (n > 0) {
        world.step(n);
        world.events();
        if (!firstLightDone && world.creatures.count > 1) {
          firstLightDone = true;
          divisionStarted = true;
          light = 1;
          applyPaletteToDocument(activeFilter, false);
          camera.frameWorld(true);
          postToFrame({ type: "evo:stage", stage: "lit" });
        }
      }
    },
    followFirst() {
      if (world.creatures.count > 0) {
        const cid = world.creatures.id[0];
        followedId = cid;
        camera.follow(cid, world.creatures.x[0], world.creatures.y[0]);
        showCreatureNote(0);
      }
    },
    followMostComplex() {
      const n = world.creatures.count;
      if (n === 0) return;
      const counts = world.creatures.segmentCount;
      let best = 0;
      let bestScore = -1;
      for (let i = 0; i < n; i++) {
        const sc = counts[i];
        if (sc > bestScore) {
          bestScore = sc;
          best = i;
        }
      }
      const cid = world.creatures.id[best];
      followedId = cid;
      camera.follow(cid, world.creatures.x[best], world.creatures.y[best]);
      showCreatureNote(best);
    },
  };

  postToFrame({
    type: "evo:game-ready",
    lifeStage: holdView === "first" ? "dividing" : firstLightDone ? "lit" : "blank",
  });

  let lastMs = performance.now();
  let trialFrameNum = 0;
  function tick(nowMs) {
    const dtMs = Math.max(1, Math.min(100, nowMs - lastMs));
    lastMs = nowMs;
    smoothFrameMs = smoothFrameMs * 0.9 + dtMs * 0.1;

    // During silent off-screen trials, draw immediately on boot then throttle cleanly
    // so running a trial never slows the live game noticeably.
    if (evo.trial) {
      trialFrameNum++;
      if (trialFrameNum > 3 && trialFrameNum % 6 !== 0) {
        requestAnimationFrame(tick);
        return;
      }
    }

    // Smoothly lower simulation steps per frame on slow machines instead of stuttering.
    if (smoothFrameMs > 24) {
      adaptiveScale = Math.max(0.28, adaptiveScale * 0.96);
    } else if (smoothFrameMs < 19) {
      adaptiveScale = Math.min(1.0, adaptiveScale * 1.02);
    }

    // Hold-to-light gently warms and feeds nearby water.
    if (lamp && lamp.active) {
      lampStrength = Math.min(1, lampStrength + dtMs * 0.005);
      world.feed(lamp.x, lamp.y, 0.06);
    } else {
      lampStrength = Math.max(0, lampStrength - dtMs * 0.006);
    }

    let stepsToRun = 0;
    if (holdView === "blank" || holdView === "first") {
      stepsToRun = 0;
    } else if (!divisionStarted) {
      // Wait quietly with the living founding cell until touched or wished upon.
      stepsToRun = 0;
    } else if (!firstLightDone) {
      // Advance rapidly through the ~37 steps to the real first division.
      stepsToRun = 4;
    } else if (evo.trial) {
      stepsToRun = 1;
    } else {
      stepAccumulator += speedLevel * adaptiveScale;
      stepsToRun = Math.min(6, Math.floor(stepAccumulator));
      stepAccumulator -= stepsToRun;
    }

    for (let s = 0; s < stepsToRun; s++) {
      world.step(1);
      stepRules(rules, world, { nowMs });
    }

    const events = world.events();
    for (const ev of events) {
      if (!ev) continue;
      if (ev.type === "birth") {
        if (!firstLightDone) {
          firstLightDone = true;
          firstLightStartMs = nowMs;
          firstLightNotifiedLit = false;
          applyPaletteToDocument(activeFilter, false);
          sound.playFirstLight();
          camera.frameWorld(false);
          setTimeout(saveSoon, 400);
        } else {
          renderer.addEffect("birth", ev.x, ev.y, nowMs);
          sound.playBirth(ev.species);
        }
      } else if (ev.type === "death") {
        renderer.addEffect("death", ev.x, ev.y, nowMs);
        sound.playDeath();
      } else if (ev.type === "kill") {
        renderer.addEffect("kill", ev.x, ev.y, nowMs);
      } else if (ev.type === "new_species") {
        renderer.addEffect("species", ev.x, ev.y, nowMs);
        sound.playNewSpecies();
      }
    }

    // Also catch division if it occurred without a separate birth event.
    if (divisionStarted && !firstLightDone && world.creatures.count >= 2) {
      firstLightDone = true;
      firstLightStartMs = nowMs;
      firstLightNotifiedLit = false;
      applyPaletteToDocument(activeFilter, false);
      sound.playFirstLight();
      camera.frameWorld(false);
      setTimeout(saveSoon, 400);
    }

    turningPoints.observe(events, world, nowMs, firstLightDone);

    // First-light illumination curve (~2.2s flood, or 0.45s cross-fade under reduced motion).
    if (holdView !== "blank" && holdView !== "first") {
      if (!firstLightDone) {
        light = 0;
      } else if (firstLightStartMs > 0) {
        const dur = camera.reducedMotion ? 450 : 2200;
        light = easeOutCubic((nowMs - firstLightStartMs) / dur);
        if (!firstLightNotifiedLit && light >= 0.92) {
          firstLightNotifiedLit = true;
          postToFrame({ type: "evo:stage", stage: "lit" });
        }
      } else {
        light = 1;
      }
    }

    // Track followed creature if active.
    let followMarker = null;
    if (followedId !== null) {
      const idx = findCreatureIndexById(followedId);
      if (idx >= 0) {
        const fx = world.creatures.x[idx];
        const fy = world.creatures.y[idx];
        camera.update(dtMs * 0.001, { x: fx, y: fy });
        const segIdx = world.creatures.firstSegment[idx] * 10;
        const r = world.segments.length > segIdx + 2 ? world.segments[segIdx + 2] : 8;
        followMarker = { active: true, x: fx, y: fy, radiusPx: Math.max(18, r * camera.zoom * 1.9) };
        if (nowMs - lastInfoRefreshMs > 1200) {
          lastInfoRefreshMs = nowMs;
          showCreatureNote(idx);
        }
      } else {
        clearFollow();
        camera.update(dtMs * 0.001, null);
      }
    } else {
      camera.update(dtMs * 0.001, null);
    }

    renderer.render(world, camera, {
      nowMs,
      light,
      reducedMotion: camera.reducedMotion,
      lamp: lampStrength > 0.001 && lamp ? { x: lamp.x, y: lamp.y, active: true, strength: lampStrength } : null,
      followMarker,
    });

    requestAnimationFrame(tick);
  }

  requestAnimationFrame(tick);
}

boot().catch((err) => {
  console.error("Evolutio game failed to start:", err);
});
