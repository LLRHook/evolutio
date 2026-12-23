// Captures all required L4 verification screenshots at 1400x860 and 420x800.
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

// Pre-evolve (or reuse cached) 2-minute (18,000 steps) and 15-minute (54,000 steps) real Vita snapshots.
const wasmBytes = fs.readFileSync(path.join(repoRoot, "genome/engine/vita.wasm"));
const lawsJson = JSON.parse(fs.readFileSync(path.join(repoRoot, "genome/game/laws.json"), "utf8"));
const cacheDir = path.join(OUT_DIR, "L4-snap-cache");
fs.mkdirSync(cacheDir, { recursive: true });
const snap2mPath = path.join(cacheDir, "snap2m.bin");
const snap15mPath = path.join(cacheDir, "snap15m.bin");

let snap2m, snap15m;
if (fs.existsSync(snap2mPath) && fs.existsSync(snap15mPath)) {
  snap2m = fs.readFileSync(snap2mPath);
  snap15m = fs.readFileSync(snap15mPath);
  console.log("Loaded cached 2-min and 15-min Vita snapshots.");
} else {
  console.log("Pre-evolving real Vita worlds for 2-minute and 15-minute captures...");
  const sim = await Vita.create({ seed: 7, laws: lawsJson, wasm: wasmBytes });
  sim.step(18000);
  snap2m = sim.snapshot();
  fs.writeFileSync(snap2mPath, snap2m);
  console.log(`  2-min snapshot ready (step ${sim.time}, ${sim.creatures.count} creatures, ${sim.species().filter((s) => s.population > 0).length} living species)`);
  sim.step(36000);
  snap15m = sim.snapshot();
  fs.writeFileSync(snap15mPath, snap15m);
  console.log(`  15-min snapshot ready (step ${sim.time}, ${sim.creatures.count} creatures, ${sim.species().filter((s) => s.population > 0).length} living species)`);
  sim.destroy();
}

function makeLives(count) {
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
    });
    if (!isSib) trunk.push(id);
  }
  return { lives, livingId: trunk[trunk.length - 1] };
}

const h = await startHarness({ bin: BIN, workDir: OUT_DIR, name: "shots" });
try {
  async function captureBothSizes(cdp, name, settleMs = 260) {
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
  }

  async function loadSnapshotInTab(cdp, snapBytes, query = "") {
    // Unload the previous frame first so its pagehide handler cannot overwrite latest.bin.
    await cdp.send("Page.navigate", { url: "about:blank" });
    await sleep(180);
    writeSaveSnapshot(snapBytes);
    await cdp.send("Page.navigate", { url: `${h.playOrigin}/frame/${query}` });
    await waitFor(
      `world loaded (${query || "default"})`,
      () => cdp.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) > 20`),
      25000,
    );
    await sleep(450);
  }

  // 1. Blank field
  const tabBlank = await h.openTab(`${h.playUrl}`);
  await waitFor("blank frame ready", () => tabBlank.eval(`window.__evolutioFrame?.stage === "blank"`), 15000);
  await captureBothSizes(tabBlank, "01-blank-field", 300);

  // 2. Mid first light
  await tabBlank.send("Page.navigate", { url: `${h.playOrigin}/frame/?view=first` });
  await waitFor("first-light view ready", () => tabBlank.eval(`Boolean(document.getElementById("game-frame")?.contentWindow?.__evolutioGame)`), 15000);
  await sleep(350);
  await captureBothSizes(tabBlank, "02-mid-first-light", 280);

  // 3. 2 minutes (18,000 steps) in default wine filter
  await loadSnapshotInTab(tabBlank, snap2m);
  await captureBothSizes(tabBlank, "03-world-2min-wine", 320);

  // 4. 15 minutes (54,000 steps) in default wine filter (rich evolved morphologies!)
  await loadSnapshotInTab(tabBlank, snap15m);
  await captureBothSizes(tabBlank, "04-world-15min-wine", 320);

  // 5. Meeting a creature (pick an evolved multi-segment creature near the centre!)
  await tabBlank.eval(`(() => {
    const win = document.getElementById("game-frame").contentWindow;
    win.__evolutioGame.followMostComplex?.() ?? win.__evolutioGame.followFirst();
  })()`);
  await sleep(500);
  await captureBothSizes(tabBlank, "05-meeting-creature", 320);
  await tabBlank.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:follow-clear" }, location.origin)`);
  await sleep(250);

  // 6. All coil states over the living world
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
    [
      "06g-coil-failed",
      "failed",
      { errorText: "That change could not take hold. Your world is untouched." },
    ],
    [
      "06h-coil-limit",
      "limit",
      { errorText: "Reached the hourly limit of 200 mind calls. Raise it in Limits to continue." },
    ],
    [
      "06i-coil-no-mind",
      "no-mind",
      {
        pendingWishText: "Make the water glow gold when they feed",
        keeperHint: "",
      },
    ],
  ];

  for (const [shotName, st, data] of coilStates) {
    await tabBlank.eval(`window.__evolutioFrame.setCoilStateForTest(${JSON.stringify(st)}, ${JSON.stringify(data)})`);
    await captureBothSizes(tabBlank, shotName, 220);
  }
  await tabBlank.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {})`);

  // 7. Lineage with 1, 12, and 200 versions
  for (const [shotName, count] of [
    ["07a-lineage-1", 1],
    ["07b-lineage-12", 12],
    ["07c-lineage-200", 200],
  ]) {
    const { lives, livingId } = makeLives(count);
    await tabBlank.eval(
      `window.__evolutioFrame.openLineageWithLives(${JSON.stringify(lives)}, ${JSON.stringify(livingId)})`,
    );
    await captureBothSizes(tabBlank, shotName, 320);
  }
  await tabBlank.eval(`window.__evolutioFrame.closeLineage()`);
  await sleep(300);

  // 8. Litter (three live round dishes from the same world!)
  const litterCands = [
    { id: "cand-1", title: "Abyssal glow", note: "Deep blue water with warm amber swimmers.", url: "/game/?filter=abyss" },
    { id: "cand-2", title: "Moss garden", note: "Lush green field with pale rose fronds.", url: "/game/?filter=moss" },
    { id: "cand-3", title: "Indigo tide", note: "Twilight indigo with sunlit golden trails.", url: "/game/?filter=indigo" },
  ];
  await tabBlank.eval(`window.__evolutioFrame.openLitterForTest("wish-demo", ${JSON.stringify(litterCands)})`);
  await sleep(1100);
  await captureBothSizes(tabBlank, "08-litter", 350);
  await tabBlank.eval(`window.__evolutioFrame.closeLitter()`);
  await sleep(300);

  // 9. Second filter pair (abyss: #0B3F5E / #FFC48A)
  await loadSnapshotInTab(tabBlank, snap15m, "?filter=abyss");
  await captureBothSizes(tabBlank, "09-filter-abyss", 320);

  // 10. Reduced motion (with coil open so focus/layout and calm styling are visible)
  await tabBlank.setReducedMotion(true);
  await loadSnapshotInTab(tabBlank, snap15m, "");
  await tabBlank.eval(`window.__evolutioFrame.setCoilStateForTest("open", { draft: "Keep the water calm and steady" })`);
  await captureBothSizes(tabBlank, "10-reduced-motion", 300);

  console.log(`ALL SCREENSHOTS CAPTURED IN ${SHOTS}`);
} finally {
  await h.cleanup();
}
