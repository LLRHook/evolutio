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

  // Verify the first life captures and stores a real live portrait via PUT /api/portrait.
  const portraitCheck = await waitFor(
    "first life portrait uploaded and readable via /api/portrait",
    async () =>
      await play.eval(`(async () => {
        const life = window.__evolutioFrame?.currentLife;
        if (!life) return null;
        const res = await fetch("/api/portrait/" + encodeURIComponent(life), { cache: "no-store" });
        if (!res.ok) return null;
        const buf = await res.arrayBuffer();
        return buf.byteLength > 1000 ? { life, bytes: buf.byteLength, type: res.headers.get("content-type") } : null;
      })()`),
    12000,
    300,
  );
  console.log(`PASS 3b/5 real portrait saved for first life ${portraitCheck.life} (${portraitCheck.bytes} bytes, ${portraitCheck.type})`);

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

  // Verify plug-in rules auto-loading: spore-return is enabled by default, gentle-tide is switched off.
  const activeRules = await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.activeRules`);
  if (!Array.isArray(activeRules) || !activeRules.includes("spore-return") || activeRules.includes("gentle-tide")) {
    throw new Error(`Expected spore-return active and gentle-tide off, got ${JSON.stringify(activeRules)}`);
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
  console.log("PASS 5/7 plug-in rules (spore-return + hand-added rule) loaded automatically");

  // PASS 6/7: Life must never end for good — kill every creature, verify spore arrives and survives save/restore!
  const afterKill = await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.killAll()`);
  if (afterKill !== 0) throw new Error(`Expected 0 creatures after killAll, got ${afterKill}`);
  await waitFor(
    "spore drifts in and wakes new life after extinction",
    () => play.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 1`),
    14000,
    250,
  );
  // Now kill everything again, save while empty, reload, and confirm spore still arrives after restore!
  await play.eval(`(() => {
    const w = document.getElementById("game-frame").contentWindow;
    w.__evolutioGame.killAll();
    w.postMessage({ type: "evo:save-request" }, location.origin);
  })()`);
  await sleep(600);
  await play.send("Page.reload", {});
  await waitFor(
    "empty world restored in lit stage and revived by drifting spore",
    () => play.eval(`(() => {
      const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
      return g && g.stage === "lit" && g.creatures >= 1;
    })()`),
    16000,
    250,
  );
  // Save revived world and confirm it survives reload with life intact.
  await play.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:save-request" }, location.origin)`);
  await sleep(600);
  await play.send("Page.reload", {});
  await waitFor(
    "revived spore colony persists across save and restore",
    () => play.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 1`),
    15000,
  );
  console.log("PASS 6/7 life never ends for good (spore-return revives empty world and survives save/restore)");

  // PASS 7/7: Coil suggestions stay compact at 900x600 and 420x800 and publish --evo-frame-bottom across iframe!
  for (const [w, vh, minTopRatio] of [
    [900, 600, 0.56],
    [420, 800, 0.66],
  ]) {
    await play.setViewport(w, vh);
    await play.eval(`window.__evolutioFrame.setCoilStateForTest("stirring", {
      suggestions: [
        "Let me grow spikes when I eat enough",
        "Let me live on through my children",
        "Give me places to hide from hunters"
      ]
    })`);
    await sleep(300);
    const geom = await play.eval(`(() => {
      const coilRect = document.getElementById("coil-root").getBoundingClientRect();
      const g = document.getElementById("game-frame").contentWindow.__evolutioGame;
      return { top: Math.round(coilRect.top), height: Math.round(coilRect.height), frameBottom: g.frameBottomPx };
    })()`);
    if (geom.top < vh * minTopRatio || geom.frameBottom < geom.height) {
      throw new Error(`Coil suggestions too tall or frameBottom stale at ${w}x${vh}: ${JSON.stringify(geom)}`);
    }
  }
  console.log("PASS 7/7 compact coil suggestions stay clear of game centre and publish live --evo-frame-bottom");
  console.log("SUITE_WORLD PASSED (7/7).");
} finally {
  await h.cleanup();
}
