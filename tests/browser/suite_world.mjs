// Browser acceptance suite 1: first light, first division, returning player,
// water touches (feed, stir, light hold), following & meeting a creature, and rules auto-loading.
import fs from "node:fs";
import path from "node:path";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const BIN = path.resolve(process.argv[2] || "");
const WORK = path.resolve(process.argv[3] || "");
if (!BIN || !WORK) {
  console.error("Usage: node suite_world.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

const h = await startHarness({ bin: BIN, workDir: WORK, name: "world" });
try {
  const play = await h.openTab(h.playUrl);
  await play.setViewport(960, 600);
  await waitFor("frame loaded", async () => (await play.eval("location.pathname")) === "/frame/");
  await waitFor(
    "game booted in blank first-light stage",
    async () =>
      await play.eval(`(() => {
        const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
        return g && g.stage === "blank" && g.creatures === 1;
      })()`),
  );

  const blankPrompt = await play.eval(`document.querySelector(".coil-prompt")?.textContent || ""`);
  if (!blankPrompt.includes("This is alive. What should it become?")) {
    throw new Error(`Unexpected blank prompt: ${blankPrompt}`);
  }
  console.log("PASS 1/5 blank first-light screen with 1 real cell and prompt");

  // Touch the cell to trigger real first division and first light!
  await play.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 480, y: 280, button: "left", clickCount: 1 });
  await play.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: 480, y: 280, button: "left", clickCount: 1 });

  await waitFor(
    "real first division and lit stage",
    async () =>
      await play.eval(`(() => {
        const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
        return g && g.stage === "lit" && g.creatures >= 2;
      })()`),
    15000,
  );
  await waitFor(
    "coil settled into resting state after first light",
    async () => (await play.eval(`window.__evolutioFrame?.coilState`)) === "resting",
    10000,
  );
  console.log("PASS 2/5 real first division triggered first light and resting coil");

  // Fast-forward a bit, save, then reload to verify a returning player skips the intro!
  await play.eval(`(() => {
    const g = document.getElementById("game-frame").contentWindow.__evolutioGame;
    g.fastForward(4500);
  })()`);
  await play.eval(`(() => {
    document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:save-request" }, location.origin);
  })()`);
  await sleep(700);

  await play.send("Page.reload", {});
  await waitFor(
    "returning player lands straight in lit world without blank intro",
    async () =>
      await play.eval(`(() => {
        const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
        const f = window.__evolutioFrame;
        return g && f && g.stage === "lit" && g.creatures > 10 && f.coilState === "resting";
      })()`),
    15000,
  );
  console.log("PASS 3/5 returning player goes straight back to living world with no intro");

  // Test feed tap, fast stir drag, and follow/meeting a creature.
  const beforeTime = await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.time`);
  // Tap empty corner to feed
  await play.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 180, y: 180, button: "left", clickCount: 1 });
  await play.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: 180, y: 180, button: "left", clickCount: 1 });
  // Fast stir drag across centre
  await play.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 500, y: 420, button: "left", clickCount: 1 });
  await play.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 640, y: 420, buttons: 1 });
  await play.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 780, y: 430, buttons: 1 });
  await play.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: 780, y: 430, button: "left", clickCount: 1 });
  await sleep(300);
  const afterTime = await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.time`);
  if (!(afterTime > beforeTime)) throw new Error("World did not keep stepping after feed and stir");

  // Meet a creature (follow it and verify plain sentences with no numbers table).
  await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.followFirst()`);
  const meeting = await waitFor(
    "creature meeting note visible",
    async () =>
      await play.eval(`(() => {
        const doc = document.getElementById("game-frame").contentDocument;
        const note = doc.getElementById("creature-note");
        if (!note || !note.classList.contains("visible")) return null;
        return {
          name: doc.getElementById("creature-name").textContent.trim(),
          body: doc.getElementById("creature-body").textContent.trim(),
          hasTable: Boolean(note.querySelector("table")),
        };
      })()`),
  );
  if (!meeting.name || meeting.body.length < 25 || meeting.hasTable) {
    throw new Error(`Invalid creature meeting card: ${JSON.stringify(meeting)}`);
  }
  console.log(`PASS 4/5 feed, stir, and meeting creature (${meeting.name}: "${meeting.body}")`);

  // Verify plug-in rules auto-loading: gentle_tide.js is shipped switched off, so activeRules is empty.
  const activeRules = await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.activeRules`);
  if (!Array.isArray(activeRules) || activeRules.length !== 0) {
    throw new Error(`Expected switched-off example rule not to run, got ${JSON.stringify(activeRules)}`);
  }
  // Drop an enabled rule via hand-edit and confirm auto-discovery loads and runs it!
  fs.writeFileSync(
    path.join(h.dataDir, "genome/game/rules/auto_feed_pulse.js"),
    `export default { name: "auto-feed-pulse", every: 10, apply(world) { world.feed(700, 450, 0.2); } };\n`,
  );
  await waitFor(
    "new rule auto-loaded after hand edit",
    async () =>
      await play.eval(`(() => {
        const r = document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.activeRules || [];
        return r.includes("auto-feed-pulse");
      })()`),
    20000,
  );
  console.log("PASS 5/5 plug-in rule in game/rules/*.js loaded automatically");
  console.log("SUITE_WORLD PASSED (5/5).");
} finally {
  await h.cleanup();
}
