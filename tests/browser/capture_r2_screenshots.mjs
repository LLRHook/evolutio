// Captures targeted Round 2 screenshots for the newly added/changed visual states ONLY:
// held birth, world that cannot be opened, failing rule notice, quiet hints, second window lock,
// and small-window litter (640x420 & 360x560).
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
  console.error("Usage: node capture_r2_screenshots.mjs <evolutio-bin> <evidence-dir>");
  process.exit(2);
}

const SHOTS = path.join(OUT_DIR, "screenshots", "r2");
fs.mkdirSync(SHOTS, { recursive: true });

// Build a lively 2-minute evolved snapshot for realistic backgrounds.
async function buildLivelySnap() {
  const wasm = fs.readFileSync(path.join(repoRoot, "genome/engine/vita.wasm"));
  const laws = JSON.parse(fs.readFileSync(path.join(repoRoot, "genome/game/laws.json"), "utf8"));
  const w = await Vita.create({ seed: 7, laws, wasm });
  w.step(16000);
  const bytes = w.snapshot();
  w.destroy();
  return bytes;
}

const snap = await buildLivelySnap();

const h = await startHarness({ bin: BIN, workDir: OUT_DIR, name: "r2shots" });
try {
  const tab = await h.openTab(h.playUrl);

  // 1. Pre-first-light hint on blank field (1400x860)
  await tab.setViewport(1400, 860);
  await waitFor("blank stage and game ready", () => tab.eval(`window.__evolutioFrame?.stage === "blank" && Boolean(document.getElementById("game-frame")?.contentWindow?.__evolutioGame)`), 15000);
  await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.showHintForTest("touch-cell", "Touch the cell to begin, or type a wish below.")`);
  await sleep(300);
  await tab.screenshot(path.join(SHOTS, "r2-04-hint-first-light-1400x860.png"));
  console.log("Captured r2-04-hint-first-light-1400x860.png");

  // Load lively world for the remaining states.
  await tab.send("Page.navigate", { url: "about:blank" });
  await sleep(250);
  const curLife = fs.readFileSync(path.join(h.dataDir, "current"), "utf8").trim();
  const saveDir = path.join(h.dataDir, "saves", curLife);
  fs.mkdirSync(saveDir, { recursive: true });
  fs.writeFileSync(path.join(saveDir, "latest.bin"), snap);
  await tab.setViewport(1400, 860);
  await tab.send("Page.navigate", { url: `${h.playOrigin}/frame/` });
  await waitFor("lively world", () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 30`), 20000);
  await sleep(400);

  async function capPair(name) {
    for (const [w, vh, tag] of [[1400, 860, "1400x860"], [420, 800, "420x800"]]) {
      await tab.setViewport(w, vh);
      await sleep(320);
      await tab.screenshot(path.join(SHOTS, `${name}-${tag}.png`));
      console.log(`Captured ${name}-${tag}.png`);
    }
  }

  // 2. Water hint over living world
  await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.showHintForTest("feed", "Tap clear water to drop food.")`);
  await capPair("r2-05-hint-water");
  await tab.eval(`document.getElementById("game-frame").contentDocument.getElementById("hint-line").classList.remove("visible")`);

  // 3. Held birth (save-held) with clear cost and save reason
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("save-held", { errorText: "Your disk appears to be full" })`);
  await capPair("r2-01-held-birth");
  await tab.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {})`);

  // 4. Failing rule paused + mend wish offered
  await tab.eval(`(() => {
    const doc = document.getElementById("game-frame").contentDocument;
    const hud = doc.getElementById("hud");
    hud.innerHTML = '<p class="hud-title">A rule (“storm-tide”) was paused</p><p class="hud-detail">It ran into an error, so it was switched off to keep the world moving.</p>';
    hud.classList.add("visible");
    window.__evolutioFrame.setCoilStateForTest("stirring", { suggestions: ['Mend the "storm-tide" rule so it runs without errors'] });
  })()`);
  await capPair("r2-03-failing-rule");
  await tab.eval(`(() => {
    const hud = document.getElementById("game-frame").contentDocument.getElementById("hud");
    hud.classList.remove("visible");
    hud.textContent = "";
    window.__evolutioFrame.setCoilStateForTest("resting", {});
  })()`);

  // 5. Second window lock overlay
  await tab.eval(`window.__evolutioFrame.showWindowLockForTest("This world is already open in another window.")`);
  await capPair("r2-06-second-window");
  await tab.eval(`window.__evolutioFrame.hideWindowLockForTest()`);

  // 6. World that cannot be opened
  await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.showCannotOpenForTest("Your saved world could not be opened. Nothing was overwritten, and earlier moments are kept in Recovery.")`);
  await capPair("r2-02-cannot-open");
} finally {
  await h.cleanup();
}

// Fresh harness for small-window litter (640x420 & 360x560) with 3 live dishes.
const h2 = await startHarness({ bin: BIN, workDir: OUT_DIR, name: "r2shots2" });
try {
  const curLife2 = fs.readFileSync(path.join(h2.dataDir, "current"), "utf8").trim();
  const saveDir2 = path.join(h2.dataDir, "saves", curLife2);
  fs.mkdirSync(saveDir2, { recursive: true });
  fs.writeFileSync(path.join(saveDir2, "latest.bin"), snap);

  const tab2 = await h2.openTab(h2.playUrl);
  await tab2.setViewport(640, 420);
  await waitFor("host ready", () => tab2.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 30`), 20000);

  const litterCands = [
    { id: "c1", title: "Abyssal glow", note: "Deep blue water.", url: "/game/?filter=abyss" },
    { id: "c2", title: "Moss garden", note: "Lush green field.", url: "/game/?filter=moss" },
    { id: "c3", title: "Indigo tide", note: "Twilight indigo.", url: "/game/?filter=indigo" },
  ];
  await tab2.eval(`window.__evolutioFrame.openLitterForTest("wish-r2", ${JSON.stringify(litterCands)})`);
  await waitFor(
    "all 3 small-window litter dishes live",
    () => tab2.eval(`(() => {
      const frames = Array.from(document.querySelectorAll("#litter-overlay .litter-lens iframe"));
      return frames.length === 3 && frames.every((f) => (f.contentWindow?.__evolutioGame?.creatures || 0) >= 20);
    })()`),
    30000,
    250,
  );
  await sleep(500);
  await tab2.screenshot(path.join(SHOTS, "r2-07-litter-640x420.png"));
  console.log("Captured r2-07-litter-640x420.png");

  await tab2.setViewport(360, 560);
  await sleep(450);
  await tab2.screenshot(path.join(SHOTS, "r2-08-litter-360x560.png"));
  console.log("Captured r2-08-litter-360x560.png");
} finally {
  await h2.cleanup();
}

console.log(`ALL ROUND 2 SCREENSHOTS CAPTURED IN ${SHOTS}`);
