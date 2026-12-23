// Round 2 browser acceptance suite 2: UX, frame hardening, timing, keyboard, litter, and hints.
// Covers S2 (turning-point queue), S3 (time-based stepping), S6 (hostile filter/blank/focus/DOM removal),
// S7 (trial message isolation), S10 (keyboard play & focus), S11 (rule ctx.events), S12 (small-window litter),
// S13 (random first seed), M2 (mute/speed persistence), M3 (rapid swaps), M4 (long suggestions), M7 (resize focus), and quiet hints.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Vita } from "../../genome/game/vita.js";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");

const BIN = path.resolve(process.argv[2] || "");
const WORK = path.resolve(process.argv[3] || "");
if (!BIN || !WORK) {
  console.error("Usage: node suite_r2_ux.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

// --- S13: Two fresh worlds get distinct random first seeds ---
const hSeedA = await startHarness({ bin: BIN, workDir: WORK, name: "r2seeda" });
const hSeedB = await startHarness({ bin: BIN, workDir: WORK, name: "r2seedb" });
try {
  const tabA = await hSeedA.openTab(hSeedA.playUrl);
  const tabB = await hSeedB.openTab(hSeedB.playUrl);
  await waitFor("seedA booted", () => tabA.eval(`Boolean(document.getElementById("game-frame")?.contentWindow?.__evolutioGame)`), 15000);
  await waitFor("seedB booted", () => tabB.eval(`Boolean(document.getElementById("game-frame")?.contentWindow?.__evolutioGame)`), 15000);
  const seedA = await tabA.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.seed`);
  const seedB = await tabB.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.seed`);
  if (!Number.isInteger(seedA) || !Number.isInteger(seedB) || seedA === seedB) {
    throw new Error(`S13 expected distinct random seeds, got ${seedA} and ${seedB}`);
  }
  console.log(`PASS S13 distinct random first seeds (${seedA} vs ${seedB})`);
} finally {
  await hSeedA.cleanup();
  await hSeedB.cleanup();
}

const h = await startHarness({ bin: BIN, workDir: WORK, name: "r2ux" });
try {
  const tab = await h.openTab(h.playUrl);
  await tab.setViewport(960, 600);
  await waitFor("blank stage ready", () => tab.eval(`window.__evolutioFrame?.stage === "blank"`), 15000);

  // --- B3 (blank also shows Lineage & Minds) + Hints (pre-first-light hint after stillness) ---
  const blankHasLinks = await tab.eval(`Boolean(document.getElementById("action-lineage") && document.getElementById("action-minds"))`);
  if (!blankHasLinks) throw new Error("Expected Lineage and Minds available even on blank first-light screen");
  await waitFor(
    "first-light discovery hint shown after stillness",
    () => tab.eval(`(() => {
      const el = document.getElementById("game-frame")?.contentDocument?.getElementById("hint-line");
      return Boolean(el && el.classList.contains("visible") && el.textContent.includes("Touch the cell"));
    })()`),
    8000,
    250,
  );
  console.log("PASS Hints (1/2) pre-first-light hint appeared quietly after stillness");

  // --- The first wish: the drawn line itself can be clicked, and typing at once writes ---
  const line = JSON.parse(await tab.eval(`(() => {
    const r = document.querySelector("#coil-form .coil-svg").getBoundingClientRect();
    return JSON.stringify({ x: r.left + 150, y: r.top + 54 });
  })()`));
  for (const dy of [0, 5]) {
    await tab.eval(`document.activeElement?.blur()`);
    for (const type of ["mousePressed", "mouseReleased"]) {
      await tab.send("Input.dispatchMouseEvent", { type, x: line.x, y: line.y + dy, button: "left", clickCount: 1 });
    }
    const got = await tab.eval(`document.activeElement?.id + "|" + window.__evolutioFrame.stage`);
    if (got !== "wish-input|blank") throw new Error(`a click ${dy} px below the writing line gave ${got}`);
  }
  await tab.eval(`document.activeElement.blur()`);
  await tab.eval(`document.getElementById("game-frame").contentWindow.dispatchEvent(new KeyboardEvent("keydown", { key: "f", bubbles: true, cancelable: true }))`);
  await tab.send("Input.insertText", { text: "ish" });
  const typed = await tab.eval(`document.getElementById("wish-input").value + "|" + window.__evolutioFrame.stage`);
  if (typed !== "fish|blank") throw new Error(`typing on the first screen gave ${typed}`);
  await tab.eval(`(() => { const i = document.getElementById("wish-input"); i.value = ""; i.dispatchEvent(new Event("input", { bubbles: true })); i.blur(); })()`);
  console.log("PASS the first screen: the drawn line takes a click, and typing at once writes the wish");

  // --- S10: Keyboard-only first light (Enter), hidden Stop-following, feed (F), meet (M), lineage focus restore ---
  const closeHiddenInitially = await tab.eval(`(() => {
    const btn = document.getElementById("game-frame").contentDocument.getElementById("creature-close");
    return btn.hidden === true && btn.tabIndex === -1;
  })()`);
  if (!closeHiddenInitially) throw new Error("S10 Stop-following button must be hidden/unfocusable when not following");

  await tab.eval(`document.getElementById("game-frame").contentWindow.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
  await waitFor("S10 Enter triggered first light", () => tab.eval(`window.__evolutioFrame.stage === "lit" && window.__evolutioFrame.coilState === "resting"`), 15000);

  // --- S3 (part 1): Pace the REAL game loop at 30 Hz and 60 Hz on a small world (must stay >= 120 steps/s) ---
  await tab.setViewport(240, 160);
  await sleep(400);
  const measureRealHz = async (hz) => {
    await tab.eval(`(() => {
      const w = document.getElementById("game-frame").contentWindow;
      if (!w.__origRaf) w.__origRaf = w.requestAnimationFrame.bind(w);
      w.__pacedFrames = 0;
      let next = w.performance.now();
      w.requestAnimationFrame = (cb) => {
        next = Math.max(next + 1000 / ${hz}, w.performance.now());
        return w.setTimeout(() => { w.__pacedFrames++; cb(w.performance.now()); }, next - w.performance.now());
      };
    })()`);
    // Wait long enough for any frame-interval throttle to settle before measuring.
    await sleep(3000);
    const a = await tab.eval(`(() => { const w = document.getElementById("game-frame").contentWindow; return { t: w.__evolutioGame.time, f: w.__pacedFrames, p: w.performance.now(), n: w.__evolutioGame.creatures }; })()`);
    await sleep(2500);
    const b = await tab.eval(`(() => { const w = document.getElementById("game-frame").contentWindow; return { t: w.__evolutioGame.time, f: w.__pacedFrames, p: w.performance.now(), n: w.__evolutioGame.creatures }; })()`);
    const sec = (b.p - a.p) / 1000;
    return { hz, creatures: b.n, fps: Number(((b.f - a.f) / sec).toFixed(1)), stepsPerSec: Number(((b.t - a.t) / sec).toFixed(1)) };
  };
  const s3_30 = await measureRealHz(30);
  const s3_60 = await measureRealHz(60);
  await tab.eval(`(() => { const w = document.getElementById("game-frame").contentWindow; if (w.__origRaf) w.requestAnimationFrame = w.__origRaf; })()`);
  await tab.setViewport(960, 600);
  await sleep(200);
  if (s3_30.stepsPerSec < 120 || s3_60.stepsPerSec < 120) {
    throw new Error(`S3 real game loop crawled below 120 steps/s at Normal speed: 30Hz=${JSON.stringify(s3_30)} 60Hz=${JSON.stringify(s3_60)}`);
  }
  console.log(`PASS S3 (1/2) real game loop refresh-independent: 30Hz=${s3_30.stepsPerSec} steps/s (${s3_30.fps} fps), 60Hz=${s3_60.stepsPerSec} steps/s (${s3_60.fps} fps)`);

  // --- S3 (heavy steps): even when one step costs 9 ms, every frame has room for one, so the world must not crawl ---
  const slowRule = path.join(h.dataDir, "genome/game/rules/slow_step.js");
  fs.writeFileSync(slowRule, `export default { name: "slow-step", every: 1, apply() { const t = performance.now(); while (performance.now() - t < 9) {} } };\n`);
  const slowRunning = (want) => tab.eval(`document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.activeRules.includes("slow-step") === ${want}`);
  await waitFor("slow rule running", () => slowRunning(true), 20000);
  await tab.setViewport(240, 160); // small, so that software drawing is not what limits the speed
  await sleep(3000);
  const heavy = await tab.eval(`new Promise((done) => {
    const w = document.getElementById("game-frame").contentWindow, g = w.__evolutioGame, t = g.time, p = w.performance.now();
    let frames = 0;
    const count = () => { frames++; const ms = w.performance.now() - p; if (ms < 3000) w.requestAnimationFrame(count); else done({ perFrame: (g.time - t) / frames, perSecond: ((g.time - t) / ms) * 1000 }); };
    w.requestAnimationFrame(count);
  })`);
  await tab.setViewport(960, 600);
  fs.rmSync(slowRule, { force: true });
  await waitFor("slow rule gone", () => slowRunning(false), 20000);
  // The world has lived a while by now and may have a suggestion to show.
  await tab.eval(`document.getElementById("action-dismiss")?.click()`);
  await waitFor("coil resting after the slow rule", () => tab.eval(`window.__evolutioFrame.coilState === "resting"`), 5000);
  if (heavy.perFrame < 0.9) throw new Error(`S3 heavy steps made the world crawl: ${JSON.stringify(heavy)}`);
  console.log(`PASS S3 (heavy steps) 9 ms per step still gives ${heavy.perFrame.toFixed(2)} steps a frame, ${heavy.perSecond.toFixed(1)} a second`);

  // --- S2: Real turning-point queue holds milestones while coil is busy, survives reload, and delivers when resting ---
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for S2", () => tab.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await sleep(150);
  await tab.eval(`(() => {
    const g = document.getElementById("game-frame").contentWindow.__evolutioGame;
    for (let i = 0; i < 6 && g.turningPointsState.queue.length < 2; i++) {
      g.fastForward(4000, { observeTurningPoints: true });
    }
  })()`);
  const s2Queued = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.turningPointsState`);
  if (!s2Queued.queue || s2Queued.queue.length < 1) {
    throw new Error(`S2 expected real world milestones queued while coil was busy, got ${JSON.stringify(s2Queued)}`);
  }
  // Save & reload to prove the live queue persists across saves and delivers once coil rests.
  await tab.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:save-request" }, location.origin)`);
  await sleep(600);
  await tab.send("Page.reload", {});
  await waitFor("S2 reloaded with queued milestones", () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 5`), 15000);
  const s2AfterReload = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.turningPointsState`);
  if (!s2AfterReload.queue || s2AfterReload.queue.length < 1) {
    throw new Error(`S2 queued milestones lost across save/reload: ${JSON.stringify(s2AfterReload)}`);
  }
  await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.setTurningPointDelaysForTest(100, 45000)`);
  await waitFor("S2 real tick delivered queued milestone into stirring coil", () => tab.eval(`window.__evolutioFrame.coilState === "stirring"`), 8000);
  await tab.eval(`document.getElementById("action-dismiss").click()`);
  await waitFor("S2 dismissed stirring back to resting", () => tab.eval(`window.__evolutioFrame.coilState === "resting"`), 5000);
  console.log(`PASS S2 real turning-point queue held ${s2Queued.queue.length} milestone(s) while busy, survived reload, and stirred coil`);

  await tab.eval(`document.getElementById("game-frame").contentWindow.dispatchEvent(new KeyboardEvent("keydown", { key: "f", bubbles: true }))`);
  await tab.eval(`document.getElementById("game-frame").contentWindow.dispatchEvent(new KeyboardEvent("keydown", { key: "m", bubbles: true }))`);
  await waitFor(
    "S10 M key followed and met a creature",
    () => tab.eval(`(() => {
      const doc = document.getElementById("game-frame").contentDocument;
      return doc.getElementById("creature-note").classList.contains("visible") && doc.getElementById("creature-close").hidden === false;
    })()`),
    5000,
  );
  const hintsDone = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.hintsDone`);
  if (!hintsDone.includes("touch-cell") || !hintsDone.includes("feed") || !hintsDone.includes("meet")) {
    throw new Error(`Hints did not retire performed actions: ${JSON.stringify(hintsDone)}`);
  }
  await tab.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:follow-clear" }, location.origin)`);

  // Lineage keyboard focus, Tab trap, and focus restore on close (S10)
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open", () => tab.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await sleep(100);
  await tab.eval(`document.getElementById("action-lineage").focus()`);
  await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", text: "\r", unmodifiedText: "\r", windowsVirtualKeyCode: 13 });
  await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
  await waitFor("lineage open", () => tab.eval(`document.getElementById("lineage-overlay").classList.contains("open")`), 5000);
  const linInitialFocus = await tab.eval(`(() => {
    const ov = document.getElementById("lineage-overlay");
    return { inLineage: ov.contains(document.activeElement), activeId: document.activeElement?.id || document.activeElement?.tagName };
  })()`);
  if (!linInitialFocus.inLineage) {
    throw new Error(`S10 opening Lineage by keyboard left focus outside Lineage: ${JSON.stringify(linInitialFocus)}`);
  }
  for (let i = 0; i < 12; i++) {
    await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 });
    await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 });
    const inLin = await tab.eval(`document.getElementById("lineage-overlay").contains(document.activeElement)`);
    if (!inLin) {
      const escaped = await tab.eval(`document.activeElement?.id || document.activeElement?.tagName`);
      throw new Error(`S10 Tab #${i + 1} escaped Lineage overlay to ${escaped}`);
    }
  }
  for (let i = 0; i < 3; i++) {
    await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, modifiers: 8 });
    await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, modifiers: 8 });
    const inLin = await tab.eval(`document.getElementById("lineage-overlay").contains(document.activeElement)`);
    if (!inLin) {
      const escaped = await tab.eval(`document.activeElement?.id || document.activeElement?.tagName`);
      throw new Error(`S10 Shift+Tab #${i + 1} escaped Lineage overlay to ${escaped}`);
    }
  }
  await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await sleep(350);
  const focusAfterLin = await tab.eval(`({
    inCoil: document.getElementById("coil-root").contains(document.activeElement),
    activeId: document.activeElement?.id || document.activeElement?.tagName
  })`);
  if (!focusAfterLin.inCoil) throw new Error(`S10 closing Lineage did not restore focus to coil: ${JSON.stringify(focusAfterLin)}`);
  console.log(`PASS S10 & Hints (2/2) keyboard first-light/feed/meet, hidden close btn, hint retirement, lineage focus & Tab trap (${focusAfterLin.activeId})`);

  // --- S6 (hostile filter, blank stage, focus inert, coil self-check) + S7 (trial msg ignored) ---
  await tab.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:filter", filter: { field: "#FFFFFF", specimen: "#FFFFFF" } }, location.origin)`);
  await tab.eval(`window.dispatchEvent(new MessageEvent("message", { origin: location.origin, source: document.getElementById("game-frame").contentWindow, data: { type: "evo:filter", filter: { field: "#FFFFFF", specimen: "#FFFFFF" } } }))`);
  await sleep(150);
  const safeSpec = await tab.eval(`getComputedStyle(document.documentElement).getPropertyValue("--specimen").trim().toLowerCase()`);
  if (safeSpec === "#ffffff") throw new Error("S6 white-on-white filter was not corrected by contrast floor!");

  await tab.eval(`window.dispatchEvent(new MessageEvent("message", { origin: location.origin, source: document.getElementById("game-frame").contentWindow, data: { type: "evo:stage", stage: "blank" } }))`);
  await sleep(100);
  if ((await tab.eval(`window.__evolutioFrame.stage`)) !== "lit") throw new Error("S6 hostile blank stage reverted lit frame!");

  // S7: message from non-active iframe (#trial-host) ignored
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {})`);
  await tab.eval(`(() => {
    const f = document.createElement("iframe");
    f.src = "about:blank";
    document.getElementById("trial-host").appendChild(f);
    window.dispatchEvent(new MessageEvent("message", { origin: location.origin, source: f.contentWindow, data: { type: "evo:suggest", wishes: ["Fake trial wish"] } }));
    window.dispatchEvent(new MessageEvent("message", { origin: location.origin, source: f.contentWindow, data: { type: "evo:stage", stage: "blank" } }));
  })()`);
  await sleep(100);
  const s7Check = await tab.eval(`({
    stage: window.__evolutioFrame.stage,
    text: document.getElementById("coil-root").textContent || ""
  })`);
  if (s7Check.stage !== "lit" || s7Check.text.includes("Fake trial wish")) {
    throw new Error(`S7 trial iframe message affected live coil: ${JSON.stringify(s7Check)}`);
  }

  // S6: removing #coil-root is restored by self-check within 2.5s
  await tab.eval(`document.getElementById("coil-root").remove()`);
  await waitFor("S6 coil-root restored by frame self-check", () => tab.eval(`Boolean(document.getElementById("coil-root")?.isConnected)`), 4000);
  console.log(`PASS S6 & S7 contrast floor (${safeSpec}), blank-lock, trial isolation, and coil self-check verified`);

  // --- M2 (mute & speed persist across reload; Faster at 5.5 stays 5.5) + M7 (resize keeps focus) ---
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for M2/M7", () => tab.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  // S6 focus shield: #game-frame is inert while coil is open
  const isInert = await tab.eval(`Boolean(document.getElementById("game-frame").inert)`);
  if (!isInert) throw new Error("S6 game-frame should be inert while coil is open");

  // M7: resize while typing in #wish-input preserves focus and draft!
  await tab.eval(`(() => { const el = document.getElementById("wish-input"); el.focus(); el.value = "Still typing"; })()`);
  await tab.setViewport(780, 560);
  await sleep(200);
  const m7 = await tab.eval(`({ focused: document.activeElement?.id === "wish-input", val: document.getElementById("wish-input")?.value })`);
  if (!m7.focused || m7.val !== "Still typing") throw new Error(`M7 resize dropped focus/draft: ${JSON.stringify(m7)}`);
  await tab.setViewport(960, 600);

  // M2: toggle mute + click Faster twice (2.5 -> 4.0 -> 5.5), save, reload, click Faster again -> stays 5.5!
  await tab.eval(`document.getElementById("action-sound").click()`);
  await tab.eval(`document.getElementById("action-faster").click()`);
  await tab.eval(`document.getElementById("action-faster").click()`);
  await sleep(200);
  await tab.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:save-request" }, location.origin)`);
  await sleep(600);
  await tab.send("Page.reload", {});
  await waitFor("M2 reloaded", () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 5`), 15000);
  await sleep(300);
  const m2After = await tab.eval(`(() => {
    const g = document.getElementById("game-frame").contentWindow.__evolutioGame;
    return { muted: g.muted, speed: g.speed };
  })()`);
  if (!m2After.muted || m2After.speed !== 5.5) throw new Error(`M2 mute/speed lost across reload: ${JSON.stringify(m2After)}`);
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open", () => tab.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await tab.eval(`document.getElementById("action-faster").click()`);
  await sleep(150);
  const speedAfterFaster = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.speed`);
  if (speedAfterFaster !== 5.5) throw new Error(`M2 Faster at 5.5 dropped speed to ${speedAfterFaster}`);
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {})`);
  console.log("PASS M2 & M7 mute/speed 5.5 persisted across reload and coil resize kept focus");

  // --- M4: Very long suggestions stay inside viewport ---
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("stirring", { suggestions: [${JSON.stringify("A ".repeat(200))}, ${JSON.stringify("B ".repeat(200))}, ${JSON.stringify("C ".repeat(200))}] })`);
  await sleep(200);
  const m4Top = await tab.eval(`document.getElementById("coil-root").getBoundingClientRect().top`);
  if (m4Top < 20) throw new Error(`M4 huge suggestions ran off top of screen (top=${m4Top})`);
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {})`);

  // --- S12: Small-window litter fits inside 640x420 and 360x560 with zero cut-off ---
  const litterCands = [
    { id: "c1", title: "Abyssal glow", note: "Deep blue water.", url: "/game/?filter=abyss" },
    { id: "c2", title: "Moss garden", note: "Lush green field.", url: "/game/?filter=moss" },
    { id: "c3", title: "Indigo tide", note: "Twilight indigo.", url: "/game/?filter=indigo" },
  ];
  await tab.eval(`window.__evolutioFrame.openLitterForTest("wish-s12", ${JSON.stringify(litterCands)})`);
  await waitFor(
    "S12 all 3 litter dishes loaded",
    () => tab.eval(`(() => {
      const frames = Array.from(document.querySelectorAll("#litter-overlay .litter-lens iframe"));
      return frames.length === 3 && frames.every((f) => (f.contentWindow?.__evolutioGame?.creatures || 0) >= 5);
    })()`),
    20000,
  );
  for (const [w, vh] of [[640, 420], [360, 560]]) {
    await tab.setViewport(w, vh);
    await sleep(350);
    const bounds = await tab.eval(`(() => {
      const btns = Array.from(document.querySelectorAll("#litter-overlay .litter-choose-btn")).map((b) => Math.round(b.getBoundingClientRect().bottom));
      const cancel = Math.round(document.getElementById("litter-cancel").getBoundingClientRect().bottom);
      const visibleCounts = Array.from(document.querySelectorAll("#litter-overlay .litter-lens iframe"))
        .map((f) => f.contentWindow?.__evolutioGame?.visibleCreatureCount?.() || 0);
      return { maxChooseBottom: Math.max(...btns), cancelBottom: cancel, visibleCounts };
    })()`);
    if (bounds.maxChooseBottom > vh + 2 || bounds.cancelBottom > vh + 2) {
      throw new Error(`S12 litter cut off at ${w}x${vh}: ${JSON.stringify(bounds)}`);
    }
    if (bounds.visibleCounts.some((n) => n < 5)) {
      throw new Error(`S12 small-window litter dish showed <5 creatures at ${w}x${vh}: ${JSON.stringify(bounds)}`);
    }
  }
  await tab.eval(`window.__evolutioFrame.closeLitter()`);
  console.log("PASS M4 & S12 huge suggestions stayed inside viewport and litter fit cleanly at 640x420 & 360x560");

  // --- S11: Rules receive non-empty ctx.events without stealing events from game ---
  fs.writeFileSync(
    path.join(h.dataDir, "genome/game/rules/event_watcher.js"),
    `let seen = 0;\nexport default { name: "event-watcher", every: 1, apply(world, ctx) { if (ctx && Array.isArray(ctx.events)) seen += ctx.events.length; window.__r2EventsSeen = seen; world.events(); } };\n`,
  );
  await tab.setViewport(960, 600);
  await waitFor(
    "S11 event-watcher rule loaded and received real ctx.events",
    () => tab.eval(`(() => {
      const w = document.getElementById("game-frame")?.contentWindow;
      return w && w.__evolutioGame?.activeRules.includes("event-watcher") && Number(w.__r2EventsSeen) > 0;
    })()`),
    20000,
  );
  fs.rmSync(path.join(h.dataDir, "genome/game/rules/event_watcher.js"), { force: true });
  // Removing the file is an edit too: let the game reload before the next check uses the coil.
  await waitFor(
    "S11 game reloaded without the removed rule",
    () => tab.eval(`document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.activeRules.includes("event-watcher") === false && window.__evolutioFrame.coilState === "resting"`),
    20000,
  );
  console.log("PASS S11 plug-in rules receive non-empty per-step ctx.events without stealing from game");

  // --- Suggestions nobody touches fold away by themselves; a pointer on them keeps them ---
  await tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 5, y: 5 });
  await tab.eval(`document.activeElement?.blur(); window.__evolutioFrame.setCoilStateForTest("stirring", { suggestions: ["Let it rain"], foldAfterSeconds: 3 })`);
  const spot = JSON.parse(await tab.eval(`(() => { const r = document.querySelector(".coil-suggestion-btn").getBoundingClientRect(); return JSON.stringify({ x: r.x + r.width / 2, y: r.y + r.height / 2 }); })()`));
  await tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...spot });
  await sleep(5000);
  if ((await tab.eval(`window.__evolutioFrame.coilState`)) !== "stirring") throw new Error("Suggestions folded away under the pointer");
  await tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 5, y: 5 });
  await waitFor("ignored suggestions folded away", () => tab.eval(`window.__evolutioFrame.coilState === "resting"`), 8000);
  console.log("PASS ignored suggestions fold away and stay while a pointer is on them");

  // --- Held key: a key held while the coil takes the keyboard is released in the game ---
  // The rule tracks keys the way a mind usually writes it, with keydown and keyup only.
  fs.writeFileSync(
    path.join(h.dataDir, "genome/game/rules/held_key.js"),
    `const keys = new Set();\naddEventListener("keydown", (e) => keys.add(e.key));\naddEventListener("keyup", (e) => keys.delete(e.key));\nexport default { name: "held-key", every: 1, apply() { window.__heldKeys = [...keys]; } };\n`,
  );
  const heldKeys = () => tab.eval(`JSON.stringify(document.getElementById("game-frame")?.contentWindow?.__heldKeys || null)`);
  await waitFor("held-key rule running", async () => (await heldKeys()) === "[]", 20000);
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {}); document.getElementById("game-frame").focus()`);
  await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "d", code: "KeyD", text: "d", windowsVirtualKeyCode: 68 });
  await waitFor("game saw the held key", async () => (await heldKeys()) === '["d"]', 5000);
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("held key released when the coil took the keyboard", async () => (await heldKeys()) === "[]", 5000);
  await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: "d", code: "KeyD", windowsVirtualKeyCode: 68 });
  await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  fs.rmSync(path.join(h.dataDir, "genome/game/rules/held_key.js"), { force: true });
  await sleep(600);
  console.log("PASS held key released in the game when the coil takes the keyboard");

  // --- M3: Rapid consecutive swaps 60 ms apart on the LIVE frame stage land on the newest URL ---
  await tab.eval(`(() => {
    window.__evolutioFrame.swapStageForTest("/game/?filter=abyss&swap=1");
    setTimeout(() => window.__evolutioFrame.swapStageForTest("/game/?filter=indigo&swap=2"), 60);
  })()`);
  await waitFor(
    "M3 live stage rapid double swap landed on second URL",
    () => tab.eval(`(() => {
      const activeSrc = document.getElementById("game-frame")?.getAttribute("src") || "";
      const stagingSrc = document.getElementById("game-staging")?.getAttribute("src") || "";
      return activeSrc.includes("swap=2") && stagingSrc === "about:blank";
    })()`),
    8000,
  );
  console.log("PASS M3 rapid consecutive live stage swaps landed cleanly on the newest version");

  // --- S3 (part 2): 1,000-creature real world slows stepping gracefully without frame-time spiral ---
  const wasmBytes = fs.readFileSync(path.join(repoRoot, "genome/engine/vita.wasm"));
  const laws = JSON.parse(fs.readFileSync(path.join(repoRoot, "genome/game/laws.json"), "utf8"));
  const heavyWorld = await Vita.create({ seed: 11, laws, wasm: wasmBytes });
  heavyWorld.step(8000);
  const genomes = [];
  for (let i = 0; i < heavyWorld.creatures.count && genomes.length < 24; i += Math.max(1, Math.floor(heavyWorld.creatures.count / 24))) {
    const info = heavyWorld.inspect(i);
    if (info && info.genome) genomes.push(info.genome);
  }
  for (let k = 0; heavyWorld.creatures.count < 1020 && k < 2000 && genomes.length > 0; k++) {
    heavyWorld.spawn(genomes[k % genomes.length], 45 + ((k * 97.3) % 1310), 45 + ((k * 61.7) % 810));
  }
  heavyWorld.step(2);
  const heavySnap = heavyWorld.snapshot();
  heavyWorld.destroy();

  const curLifeHeavy = fs.readFileSync(path.join(h.dataDir, "current"), "utf8").trim();
  const heavySaveDir = path.join(h.dataDir, "saves", curLifeHeavy);
  fs.mkdirSync(heavySaveDir, { recursive: true });
  await tab.eval(`(() => { const w = document.getElementById("game-frame")?.contentWindow; if (w) w.fetch = () => new Promise(() => {}); })()`).catch(() => {});
  await tab.send("Page.navigate", { url: "about:blank" });
  await sleep(250);
  fs.writeFileSync(path.join(heavySaveDir, "latest.bin"), heavySnap);
  await tab.setViewport(240, 160);
  await tab.send("Page.navigate", { url: `${h.playOrigin}/frame/` });
  await waitFor(
    "S3 heavy 1000-creature world loaded",
    () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 950`),
    25000,
  );
  await sleep(500);
  const heavyStats = await tab.eval(`new Promise((resolve) => {
    const w = document.getElementById("game-frame").contentWindow;
    const g = w.__evolutioGame;
    const t0 = g.time;
    const win1 = [], win2 = [];
    const stepMsSamples = [];
    let prev = w.performance.now();
    let count = 0;
    function sample(now) {
      const dt = now - prev;
      prev = now;
      stepMsSamples.push(g.lastStepMs || 0);
      if (count < 20) win1.push(dt);
      else win2.push(dt);
      count++;
      if (count < 40) w.requestAnimationFrame(sample);
      else {
        const avg = (arr) => arr.reduce((s, v) => s + v, 0) / Math.max(1, arr.length);
        resolve({
          creatures: g.creatures,
          deltaSteps: g.time - t0,
          win1AvgMs: Number(avg(win1).toFixed(1)),
          win2AvgMs: Number(avg(win2).toFixed(1)),
          maxStepMs: Number(Math.max(...stepMsSamples).toFixed(1)),
          avgStepMs: Number(avg(stepMsSamples).toFixed(1)),
          stepScale: Number((g.stepScale || 0).toFixed(2)),
        });
      }
    }
    w.requestAnimationFrame(sample);
  })`);
  if (heavyStats.deltaSteps <= 0 || heavyStats.win2AvgMs > Math.max(heavyStats.win1AvgMs * 1.9, heavyStats.win1AvgMs + 40)) {
    throw new Error(`S3 1000-creature world spiraled or froze: ${JSON.stringify(heavyStats)}`);
  }
  console.log(`PASS S3 (2/2) 1,000-creature world slowed gracefully without spiral: ${JSON.stringify(heavyStats)}`);

  console.log("SUITE_R2_UX PASSED (15/15).");
} finally {
  await h.cleanup();
}
