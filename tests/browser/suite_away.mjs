// A game with something to lose can hold still while its player types a wish (evo.away).
// Covers: a plain world never pauses; with HOLD_WHILE_AWAY the world stops for the coil and the
// version tree, goes on again afterwards, and does not stop for suggestions or a working mind.
import fs from "node:fs";
import path from "node:path";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const BIN = path.resolve(process.argv[2] || "");
const WORK = path.resolve(process.argv[3] || "");
const h = await startHarness({ bin: BIN, workDir: WORK, name: "away" });
try {
  const tab = await h.openTab(h.playUrl);
  await tab.setViewport(640, 420);
  const inGame = (js) => tab.eval(`(() => { const w = document.getElementById("game-frame")?.contentWindow; const g = w?.__evolutioGame; return g ? (${js}) : null; })()`).catch(() => null);
  const coil = (state, data = {}) => tab.eval(`window.__evolutioFrame.setCoilStateForTest(${JSON.stringify(state)}, ${JSON.stringify(data)})`);
  // Steps the world takes in 1.2 s, after messages already on their way have arrived.
  const steps = async () => {
    await sleep(400);
    const before = await inGame("g.time");
    await sleep(1200);
    return (await inGame("g.time")) - before;
  };
  const expect = async (what, moving) => {
    const n = await steps();
    if (moving ? !(n > 0) : n !== 0) throw new Error(`${what}: the world took ${n} steps, expected ${moving ? "it to go on" : "none"}`);
    console.log(`PASS ${what} (${n} steps)`);
  };

  await waitFor("game ready", () => inGame("true"), 20000);
  await tab.eval(`document.getElementById("game-frame").contentWindow.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
  await waitFor("first light", () => tab.eval(`window.__evolutioFrame.stage === "lit" && window.__evolutioFrame.coilState === "resting"`), 20000);

  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open", () => tab.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await expect("a plain world goes on behind the open coil", true);
  await coil("resting");

  const main = path.join(h.dataDir, "genome/game/main.js");
  const source = fs.readFileSync(main, "utf8");
  const held = source.replace("const HOLD_WHILE_AWAY = false;", "const HOLD_WHILE_AWAY = true;");
  if (held === source) throw new Error("game/main.js no longer has the HOLD_WHILE_AWAY switch the guides describe");
  await inGame("(w.__old = true)");
  fs.writeFileSync(main, held);
  await waitFor("edited game took over", async () => (await inGame("!w.__old && g.stage === 'lit'")) === true, 20000);
  await waitFor("coil resting", () => tab.eval(`window.__evolutioFrame.coilState === "resting"`), 10000);

  await expect("the game goes on while the coil rests", true);
  await coil("stirring", { suggestions: ["Let it rain"], foldAfterSeconds: 60 });
  await expect("the game goes on while suggestions show", true);
  await coil("working", { sayText: "Working" });
  await expect("the game goes on while a mind works", true);
  await coil("resting");
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await expect("the game holds still while a wish is typed", false);
  await coil("resting");
  await expect("the game goes on afterwards", true);
  await coil("open");
  await tab.eval(`document.getElementById("action-lineage").click()`);
  await waitFor("version tree open", () => tab.eval(`!document.getElementById("lineage-overlay").hidden`), 5000);
  await expect("the game holds still behind the version tree", false);
  await tab.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  await waitFor("version tree closed", () => tab.eval(`document.getElementById("lineage-overlay").hidden`), 5000);
  await expect("the game goes on after the version tree", true);
  console.log("SUITE_AWAY PASSED (8/8).");
} finally {
  await h.cleanup();
}
