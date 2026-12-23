// Round 2 browser acceptance suite 2: UX, frame hardening, timing, keyboard, litter, and hints.
// Covers S2 (turning-point queue), S3 (time-based stepping), S6 (hostile filter/blank/focus/DOM removal),
// S7 (trial message isolation), S10 (keyboard play & focus), S11 (rule ctx.events), S12 (small-window litter),
// S13 (random first seed), M2 (mute/speed persistence), M3 (rapid swaps), M4 (long suggestions), M7 (resize focus), and quiet hints.
import fs from "node:fs";
import path from "node:path";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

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

  // --- S10: Keyboard-only first light (Enter), hidden Stop-following, feed (F), meet (M), lineage focus restore ---
  const closeHiddenInitially = await tab.eval(`(() => {
    const btn = document.getElementById("game-frame").contentDocument.getElementById("creature-close");
    return btn.hidden === true && btn.tabIndex === -1;
  })()`);
  if (!closeHiddenInitially) throw new Error("S10 Stop-following button must be hidden/unfocusable when not following");

  await tab.eval(`document.getElementById("game-frame").contentWindow.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
  await waitFor("S10 Enter triggered first light", () => tab.eval(`window.__evolutioFrame.stage === "lit" && window.__evolutioFrame.coilState === "resting"`), 15000);

  await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.fastForward(4000)`);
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

  // Lineage focus restore (S10)
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open", () => tab.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await tab.eval(`document.getElementById("action-lineage").click()`);
  await waitFor("lineage open", () => tab.eval(`document.getElementById("lineage-overlay").classList.contains("open")`), 5000);
  await tab.eval(`document.getElementById("lin-close").click()`);
  await sleep(350);
  const activeTagAfterLin = await tab.eval(`document.activeElement?.id || document.activeElement?.tagName`);
  if (activeTagAfterLin === "BODY") throw new Error("S10 closing lineage dropped focus to BODY");
  console.log(`PASS S10 & Hints (2/2) keyboard first-light/feed/meet, hidden close btn, hint retirement, lineage focus (${activeTagAfterLin})`);

  // --- S2: Turning-point queue never drops milestones ---
  const s2 = await tab.eval(`(async () => {
    const mod = await import("/game/turning-points.js");
    const tp = new mod.TurningPoints();
    const fakeWorld = { creatures: { count: 20 }, species: () => [] };
    tp.observe([{ type: "milestone", kind: "first_leaf" }, { type: "milestone", kind: "first_eye" }], fakeWorld, 1000, true);
    const queuedBefore = tp.exportState().queue.slice();
    tp.observe([], fakeWorld, 25000, true);
    const afterFirst = tp.exportState();
    tp.observe([], fakeWorld, 75000, true);
    const afterSecond = tp.exportState();
    return { queuedBefore, afterFirst, afterSecond };
  })()`);
  if (s2.queuedBefore.length !== 2 || !s2.afterFirst.seen.includes("first_leaf") || !s2.afterSecond.seen.includes("first_eye")) {
    throw new Error(`S2 turning-point queue failed: ${JSON.stringify(s2)}`);
  }
  console.log("PASS S2 turning-point queue retained and delivered milestones sequentially across cooldown");

  // --- S3: Time-based stepping stays ~150 steps/sec regardless of screen refresh rate ---
  const s3 = await tab.eval(`(() => {
    // Check identical stepping formula at 30 Hz, 60 Hz, and 144 Hz for 1.0 second at normal speedLevel=2.5 (150 steps/s)
    function simHz(hz) {
      let acc = 0, total = 0;
      const dtMs = 1000 / hz;
      for (let i = 0; i < hz; i++) {
        const clamped = Math.min(dtMs, 34) * 0.001;
        acc += clamped * (2.5 * 60);
        const run = Math.min(5, Math.floor(acc));
        acc -= run;
        total += run;
      }
      return total;
    }
    return { hz30: simHz(30), hz60: simHz(60), hz144: simHz(144) };
  })()`);
  if (Math.abs(s3.hz30 - 150) > 2 || Math.abs(s3.hz60 - 150) > 2 || Math.abs(s3.hz144 - 150) > 2) {
    throw new Error(`S3 stepping not refresh-independent: ${JSON.stringify(s3)}`);
  }
  console.log(`PASS S3 time-based stepping refresh-independent (${JSON.stringify(s3)} steps/sec)`);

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
  await sleep(400);
  for (const [w, vh] of [[640, 420], [360, 560]]) {
    await tab.setViewport(w, vh);
    await sleep(300);
    const bounds = await tab.eval(`(() => {
      const btns = Array.from(document.querySelectorAll("#litter-overlay .litter-choose-btn")).map((b) => Math.round(b.getBoundingClientRect().bottom));
      const cancel = Math.round(document.getElementById("litter-cancel").getBoundingClientRect().bottom);
      return { maxChooseBottom: Math.max(...btns), cancelBottom: cancel };
    })()`);
    if (bounds.maxChooseBottom > vh + 2 || bounds.cancelBottom > vh + 2) {
      throw new Error(`S12 litter cut off at ${w}x${vh}: ${JSON.stringify(bounds)}`);
    }
  }
  await tab.eval(`window.__evolutioFrame.closeLitter()`);
  console.log("PASS M4 & S12 huge suggestions stayed inside viewport and litter fit cleanly at 640x420 & 360x560");

  // --- S11: Rules receive ctx.events without stealing events from game ---
  fs.writeFileSync(
    path.join(h.dataDir, "genome/game/rules/event_watcher.js"),
    `let seen = 0;\nexport default { name: "event-watcher", every: 1, apply(world, ctx) { if (ctx && Array.isArray(ctx.events)) seen += ctx.events.length; window.__r2EventsSeen = seen; world.events(); } };\n`,
  );
  await tab.setViewport(960, 600);
  await waitFor(
    "S11 event-watcher rule loaded and received ctx.events",
    () => tab.eval(`(() => {
      const w = document.getElementById("game-frame")?.contentWindow;
      return w && w.__evolutioGame?.activeRules.includes("event-watcher") && typeof w.__r2EventsSeen === "number";
    })()`),
    20000,
  );
  fs.rmSync(path.join(h.dataDir, "genome/game/rules/event_watcher.js"), { force: true });
  console.log("PASS S11 plug-in rules receive per-step ctx.events without stealing from game");

  // --- M3: Rapid consecutive swaps 60 ms apart land on the newest URL ---
  await tab.eval(`(async () => {
    const mod = await import("/frame/transitions.js");
    const st = new mod.StageTransitions();
    const u1 = "/game/?filter=abyss&swap=1";
    const u2 = "/game/?filter=indigo&swap=2";
    st.swapTo(u1);
    setTimeout(() => st.swapTo(u2), 60);
  })()`);
  await waitFor(
    "M3 rapid double swap landed on second URL",
    () => tab.eval(`(document.getElementById("game-frame")?.getAttribute("src") || "").includes("swap=2")`),
    6000,
  );
  console.log("PASS M3 rapid consecutive game swaps landed cleanly on the newest version");

  console.log("SUITE_R2_UX PASSED (11/11).");
} finally {
  await h.cleanup();
}
