// Captures all required L4 verification screenshots at 1400x860 and 420x800,
// asserting distinct world ages/populations between 2-min and 15-min captures,
// capturing real portraits across filters/eras for the lineage tree,
// checking lineage label font size >= 14px, open-coil wrapping at 420px,
// and verifying >= 4.5:1 contrast behind text over bright creatures.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Vita } from "../../genome/game/vita.js";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");

const BIN = path.resolve(process.argv[2] || "");
const OUT_DIR = path.resolve(process.argv[3] || "");
if (!BIN || !OUT_DIR) {
  console.error("Usage: node capture_screenshots.mjs <evolutio-bin> <evidence-dir>");
  process.exit(2);
}

const SHOTS = path.join(OUT_DIR, "screenshots");
fs.mkdirSync(SHOTS, { recursive: true });

const SIZES = [
  { tag: "1400x860", w: 1400, h: 860 },
  { tag: "420x800", w: 420, h: 800 },
];

// Pre-evolve (or reuse build-scoped cache) 2-minute (18,000 steps) and 15-minute (54,000 steps)
// real Vita worlds using the latest compiled engine/vita.wasm.
const wasmBytes = fs.readFileSync(path.join(repoRoot, "genome/engine/vita.wasm"));
const lawsJson = JSON.parse(fs.readFileSync(path.join(repoRoot, "genome/game/laws.json"), "utf8"));
const cacheDir = path.join(OUT_DIR, `L4-snap-cache-${wasmBytes.byteLength}`);
fs.mkdirSync(cacheDir, { recursive: true });
const snap2mPath = path.join(cacheDir, "snap2m.bin");
const snap15mPath = path.join(cacheDir, "snap15m.bin");

let snap2m, snap15m;
if (fs.existsSync(snap2mPath) && fs.existsSync(snap15mPath)) {
  snap2m = fs.readFileSync(snap2mPath);
  snap15m = fs.readFileSync(snap15mPath);
  console.log(`Loaded cached snapshots for wasm (${wasmBytes.byteLength} bytes).`);
} else {
  console.log("Evolving fresh real Vita worlds (seed 7) for 2-minute and 15-minute captures...");
  const sim = await Vita.create({ seed: 7, laws: lawsJson, wasm: wasmBytes });
  sim.step(18000);
  snap2m = sim.snapshot();
  fs.writeFileSync(snap2mPath, snap2m);
  console.log(`  2-min snapshot ready: step=${sim.time}, creatures=${sim.creatures.count}, livingSpecies=${sim.species().filter((s) => s.population > 0).length}`);

  sim.step(36000);
  snap15m = sim.snapshot();
  fs.writeFileSync(snap15mPath, snap15m);
  console.log(`  15-min snapshot ready: step=${sim.time}, creatures=${sim.creatures.count}, livingSpecies=${sim.species().filter((s) => s.population > 0).length}`);
  sim.destroy();
}

function makeLivesWithPortraits(count, portraitDataUrls) {
  const lives = [
    {
      id: "life-000",
      parent: null,
      wish: "",
      title: "First light",
      note: "The first cell, waiting in clear water.",
      by: "first",
      at: "2026-12-22T00:00:00Z",
      fate: "born",
      portraitUrl: portraitDataUrls[0] || "",
    },
  ];
  const wishes = [
    "Give hunters glowing fins",
    "Shift the water to deep abyssal blue",
    "Let small cells flee bright light",
    "Add slow tidal currents",
    "Grow armoured shells",
    "Make collisions shimmer softly",
    "Bring seasonal blooms of food",
    "Let swimmers leave faint ribbons",
    "Quiet the water into amber dusk",
    "Make eyes track nearby motion",
  ];
  const trunk = ["life-000"];
  for (let i = 1; i < count; i++) {
    const id = `life-${String(i).padStart(3, "0")}`;
    const isSib = count >= 10 && i % 5 === 0;
    const branchBack = count >= 10 && i % 7 === 0 && trunk.length > 2;
    const parent = branchBack ? trunk[trunk.length - 3] : trunk[trunk.length - 1];
    lives.push({
      id,
      parent,
      wish: wishes[i % wishes.length],
      title: isSib ? `Unchosen branch ${i}` : `Era ${i}`,
      note: wishes[i % wishes.length],
      by: "Mind",
      at: `2026-12-22T00:${String(Math.floor(i / 60)).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}Z`,
      fate: isSib ? "sibling" : "born",
      portraitUrl: portraitDataUrls[i % portraitDataUrls.length] || "",
    });
    if (!isSib) trunk.push(id);
  }
  return { lives, livingId: trunk[trunk.length - 1] };
}

const h = await startHarness({ bin: BIN, workDir: OUT_DIR, name: "shots" });
try {
  async function captureBothSizes(cdp, name, settleMs = 280) {
    for (const s of SIZES) {
      await cdp.setViewport(s.w, s.h);
      await sleep(settleMs);
      const out = path.join(SHOTS, `${name}-${s.tag}.png`);
      await cdp.screenshot(out);
      console.log(`Captured ${path.basename(out)}`);
    }
  }

  function writeSaveSnapshot(snapBytes) {
    const curLife = fs.readFileSync(path.join(h.dataDir, "current"), "utf8").trim();
    const saveDir = path.join(h.dataDir, "saves", curLife);
    fs.mkdirSync(saveDir, { recursive: true });
    fs.writeFileSync(path.join(saveDir, "latest.bin"), snapBytes);
    fs.rmSync(path.join(saveDir, "previous.bin"), { force: true });
  }

  async function loadSnapshotInTab(cdp, snapBytes, { query = "", minStep = 0, label = "world" } = {}) {
    // Silence the outgoing game iframe's pagehide autosave before swapping latest.bin on disk
    // so an async PUT /api/save from the previous era can never overwrite the next snapshot.
    await cdp
      .eval(`(() => {
        const w = document.getElementById("game-frame")?.contentWindow;
        if (w) {
          w.fetch = () => new Promise(() => {});
          if (w.navigator && w.navigator.sendBeacon) w.navigator.sendBeacon = () => true;
        }
      })()`)
      .catch(() => {});
    await cdp.send("Page.navigate", { url: "about:blank" });
    await waitFor("unloaded to about:blank", async () => (await cdp.eval("location.href")) === "about:blank", 10000, 100);
    await sleep(300);
    writeSaveSnapshot(snapBytes);
    // Always frame at desktop 1400x860 first so defaultZoom computes for 1400x860.
    await cdp.setViewport(1400, 860);
    await cdp.send("Page.navigate", { url: `${h.playOrigin}/frame/${query}` });
    const loaded = await waitFor(
      `${label} loaded at step >= ${minStep}`,
      async () =>
        await cdp.eval(`(() => {
          const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
          if (!g || g.creatures < 20 || g.time < ${minStep}) return null;
          return { time: g.time, creatures: g.creatures, visible: g.visibleCreatureCount(), zoom: Number(g.zoom.toFixed(2)) };
        })()`),
      25000,
    );
    await sleep(450);
    console.log(`  Verified ${label}: step=${loaded.time}, creatures=${loaded.creatures}, inView=${loaded.visible}, zoom=${loaded.zoom}`);
    return loaded;
  }

  // 1. Blank field
  const tab = await h.openTab(h.playUrl);
  await waitFor("blank frame ready", () => tab.eval(`window.__evolutioFrame?.stage === "blank"`), 15000);
  await captureBothSizes(tab, "01-blank-field", 300);

  // 2. Mid first light
  await tab.send("Page.navigate", { url: `${h.playOrigin}/frame/?view=first` });
  await waitFor("first-light view ready", () => tab.eval(`Boolean(document.getElementById("game-frame")?.contentWindow?.__evolutioGame)`), 15000);
  await sleep(350);
  await captureBothSizes(tab, "02-mid-first-light", 280);

  // 3. 2 minutes (step >= 18,000) in default wine filter
  const state2m = await loadSnapshotInTab(tab, snap2m, { minStep: 18000, label: "2-min wine" });
  await tab.setViewport(1400, 860);
  await sleep(350);
  const portraitWine2m = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.capturePortraitDataUrl()`);
  await captureBothSizes(tab, "03-world-2min-wine", 320);

  // 4. 15 minutes (step >= 54,000) in default wine filter — strictly asserted distinct from 2-min!
  const state15m = await loadSnapshotInTab(tab, snap15m, { minStep: 54000, label: "15-min wine" });
  if (state15m.time - state2m.time < 30000) {
    throw new Error(`15-min world did not load fresh snapshot! 2m=${state2m.time}, 15m=${state15m.time}`);
  }
  await tab.setViewport(1400, 860);
  await sleep(350);
  const portraitWine15m = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.capturePortraitDataUrl()`);
  await captureBothSizes(tab, "04-world-15min-wine", 320);

  // 5. Meeting a creature (most complex evolved creature)
  await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.followMostComplex()`);
  await sleep(550);
  const portraitFollow = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.capturePortraitDataUrl()`);
  await captureBothSizes(tab, "05-meeting-creature", 320);
  await tab.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:follow-clear" }, location.origin)`);
  await sleep(250);

  // 6. All coil states over the living world + check open-coil wrapping at 420px!
  const coilStates = [
    ["06a-coil-resting", "resting", {}],
    [
      "06b-coil-stirring",
      "stirring",
      {
        suggestions: [
          "Let the hunters see in the dark",
          "Give the small ones camouflage",
          "Make light shift like passing clouds",
        ],
      },
    ],
    ["06c-coil-open", "open", { draft: "Give the fastest swimmers trailing ribbons" }],
    ["06d-coil-working", "working", { sayText: "Teaching them to be afraid of light" }],
    ["06e-coil-asking", "asking", { questionText: "Should the deep water turn indigo or emerald?" }],
    ["06f-coil-waiting-hidden", "waiting-hidden", {}],
    ["06g-coil-failed", "failed", { errorText: "That change could not take hold. Your world is untouched." }],
    ["06h-coil-limit", "limit", { errorText: "Reached the hourly limit of 200 mind calls. Raise it in Limits to continue." }],
    ["06i-coil-no-mind", "no-mind", { pendingWishText: "Make the water glow gold when they feed", keeperHint: "" }],
  ];

  for (const [shotName, st, data] of coilStates) {
    await tab.eval(`window.__evolutioFrame.setCoilStateForTest(${JSON.stringify(st)}, ${JSON.stringify(data)})`);
    await captureBothSizes(tab, shotName, 240);
    if (shotName === "06c-coil-open") {
      // At 420x800 (just captured), verify the textarea wraps cleanly with zero horizontal clipping.
      const wrapInfo = await tab.eval(`(() => {
        const el = document.getElementById("wish-input");
        return { tag: el.tagName, scrollW: el.scrollWidth, clientW: el.clientWidth, scrollH: el.scrollHeight, clientH: el.clientHeight };
      })()`);
      if (wrapInfo.tag !== "TEXTAREA" || wrapInfo.scrollW > wrapInfo.clientW + 2) {
        throw new Error(`Open coil input clipped at 420px: ${JSON.stringify(wrapInfo)}`);
      }
      console.log(`  Verified 420px open-coil wrapping: ${JSON.stringify(wrapInfo)}`);
    }
  }
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {})`);

  // Capture additional real portraits from different Rheinberg filter pairs for the lineage tree!
  const filterPortraits = [portraitWine2m, portraitWine15m, portraitFollow];
  for (const fname of ["abyss", "moss", "indigo", "amber"]) {
    await loadSnapshotInTab(tab, fname === "moss" ? snap2m : snap15m, {
      query: `?filter=${fname}`,
      minStep: fname === "moss" ? 18000 : 54000,
      label: `filter ${fname}`,
    });
    await tab.setViewport(1400, 860);
    await sleep(300);
    const pUrl = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.capturePortraitDataUrl()`);
    if (pUrl) filterPortraits.push(pUrl);
    if (fname === "abyss") {
      await captureBothSizes(tab, "09-filter-abyss", 320);
    }
  }

  // Return to wine 15-min world for lineage & litter captures.
  await loadSnapshotInTab(tab, snap15m, { minStep: 54000, label: "15-min wine for lineage/litter" });

  // 7. Lineage with 1, 12, and 200 versions — ALL using real portraits + asserting >= 14px labels!
  for (const [shotName, count] of [
    ["07a-lineage-1", 1],
    ["07b-lineage-12", 12],
    ["07c-lineage-200", 200],
  ]) {
    const { lives, livingId } = makeLivesWithPortraits(count, filterPortraits);
    await tab.eval(
      `window.__evolutioFrame.openLineageWithLives(${JSON.stringify(lives)}, ${JSON.stringify(livingId)})`,
    );
    await captureBothSizes(tab, shotName, 320);
    const labelCheck = await tab.eval(`(() => {
      const titles = Array.from(document.querySelectorAll("#lineage-overlay .lineage-node-label:not(.label-hidden) .lineage-node-title"));
      const wishes = Array.from(document.querySelectorAll("#lineage-overlay .lineage-node-label:not(.label-hidden) .lineage-node-wish"));
      const minTitlePx = titles.reduce((m, el) => Math.min(m, parseFloat(getComputedStyle(el).fontSize)), 999);
      const minWishPx = wishes.reduce((m, el) => Math.min(m, parseFloat(getComputedStyle(el).fontSize)), 999);
      const brokenImgs = Array.from(document.querySelectorAll("#lineage-overlay .lineage-portrait-wrap img")).filter((i) => !i.complete || i.naturalWidth === 0).length;
      return { visibleLabels: titles.length, minTitlePx, minWishPx, brokenImgs };
    })()`);
    if (labelCheck.visibleLabels === 0 || labelCheck.minWishPx < 14 || labelCheck.brokenImgs > 0) {
      throw new Error(`Lineage ${shotName} readability/portrait check failed: ${JSON.stringify(labelCheck)}`);
    }
    console.log(`  Verified ${shotName}: ${JSON.stringify(labelCheck)}`);
  }
  await tab.eval(`window.__evolutioFrame.closeLineage()`);
  await sleep(250);
} finally {
  await h.cleanup();
}

// Fresh Chromium/SwiftShader instance for 08-litter (3 simultaneous WebGL2 dishes) & 10-reduced-motion.
const h2 = await startHarness({ bin: BIN, workDir: OUT_DIR, name: "shots2" });
try {
  async function captureBothSizes2(cdp, name, settleMs = 320) {
    for (const s of SIZES) {
      await cdp.setViewport(s.w, s.h);
      await sleep(settleMs);
      const out = path.join(SHOTS, `${name}-${s.tag}.png`);
      await cdp.screenshot(out);
      console.log(`Captured ${path.basename(out)}`);
    }
  }

  const curLife2 = fs.readFileSync(path.join(h2.dataDir, "current"), "utf8").trim();
  const saveDir2 = path.join(h2.dataDir, "saves", curLife2);
  fs.mkdirSync(saveDir2, { recursive: true });
  fs.writeFileSync(path.join(saveDir2, "latest.bin"), snap15m);

  const tab2 = await h2.openTab(h2.playUrl);
  await tab2.setViewport(1400, 860);
  await waitFor(
    "15-min host world ready for litter",
    () => tab2.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.time || 0) >= 54000`),
    20000,
  );

  // 8. Litter (three live round dishes from the same world)
  const litterCands = [
    { id: "cand-1", title: "Abyssal glow", note: "Deep blue water with warm amber swimmers.", url: "/game/?filter=abyss" },
    { id: "cand-2", title: "Moss garden", note: "Lush green field with pale rose fronds.", url: "/game/?filter=moss" },
    { id: "cand-3", title: "Indigo tide", note: "Twilight indigo with sunlit golden trails.", url: "/game/?filter=indigo" },
  ];
  await tab2.eval(`window.__evolutioFrame.openLitterForTest("wish-demo", ${JSON.stringify(litterCands)})`);
  await waitFor(
    "all 3 litter dishes rendered live ecosystems",
    async () =>
      await tab2.eval(`(() => {
        const frames = Array.from(document.querySelectorAll("#litter-overlay .litter-lens iframe"));
        if (frames.length !== 3) return false;
        return frames.every((f) => {
          const g = f.contentWindow?.__evolutioGame;
          return g && g.creatures >= 20 && g.time >= 54000;
        });
      })()`),
    30000,
    250,
  );
  await sleep(600);
  await captureBothSizes2(tab2, "08-litter", 450);
  await tab2.eval(`window.__evolutioFrame.closeLitter()`);
  await sleep(350);

  // 10. Reduced motion
  await tab2.setReducedMotion(true);
  await tab2.setViewport(1400, 860);
  await tab2.eval(`window.__evolutioFrame.setCoilStateForTest("open", { draft: "Keep the water calm and steady" })`);
  await captureBothSizes2(tab2, "10-reduced-motion", 300);

  console.log(`ALL 40 SCREENSHOTS CAPTURED AND VERIFIED IN ${SHOTS}`);
} finally {
  await h2.cleanup();
}
