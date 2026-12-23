// Round 2 browser acceptance suite 1: "A world is never lost" safety tests.
// Covers B1 (all 4 ways in: >512 species, 2nd onSave + evo.keep, load 500, damaged latest + good previous),
// B2 (held birth with retry/proceed), B3 (genre swap + restart + Ctrl+E/Escape),
// S1 (guarded failing rule), S4 (kernel held wish across close/reopen), S8 (second window lock/takeover), S9 (broken laws.json trial).
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Vita } from "../../genome/game/vita.js";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");

const BIN = path.resolve(process.argv[2] || "");
const WORK = path.resolve(process.argv[3] || "");
if (!BIN || !WORK || WORK === repoRoot) {
  console.error("Usage: node suite_r2_safety.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

const mindScript = path.join(WORK, "L4-r2-safety-mind.py");
fs.mkdirSync(WORK, { recursive: true });
fs.writeFileSync(
  mindScript,
  `import sys
prompt = sys.stdin.read()
if "card-genre-swap" in prompt:
    print("<say>Turning the dish into a quiet card table.</say>")
    print('<write path="game/index.html">')
    print('''<!doctype html><html><body style="margin:0;background:#19352b;color:#f4f0e4;display:grid;place-items:center;height:100vh;font-family:sans-serif">
<main><h1 id="card-title">Quiet Cards</h1><button id="draw-btn" type="button">Draw a card</button><canvas id="c" width="240" height="80"></canvas></main>
<script>
const ctx = document.getElementById("c").getContext("2d");
let t = 0;
function loop(){ t++; ctx.fillStyle="#19352b"; ctx.fillRect(0,0,240,80); ctx.fillStyle="#f4f0e4"; ctx.fillRect(20+(t%120),20,40,40); requestAnimationFrame(loop); }
requestAnimationFrame(loop);
</script></body></html>''')
    print("</write>")
    print('<done title="Quiet Cards">Switched to a standalone card game.</done>')
else:
    print("<say>Adjusting the water gently.</say>")
    print('<change path="game/laws.json">')
    print("<old>")
    print('  "temperature": 1.0,')
    print("</old>")
    print("<new>")
    print('  "temperature": 1.05,')
    print("</new>")
    print("</change>")
    print('<done title="Warmer water">Warmed the water slightly.</done>')
`,
);

// Build a >512 living species snapshot with real Vita WASM (B1a) using varied segment morphologies.
async function buildManySpeciesSnapshot() {
  const wasm = fs.readFileSync(path.join(repoRoot, "genome/engine/vita.wasm"));
  const laws = JSON.parse(fs.readFileSync(path.join(repoRoot, "genome/game/laws.json"), "utf8"));
  laws.mutation_rate = 0.5;
  laws.species_threshold = 0.25;
  laws.light_intensity = 1.5;
  const w = await Vita.create({ seed: 19, laws, wasm });
  const kinds = ["leaf", "mouth", "spike", "tail", "eye", "shell", "store"];
  const base = w.inspect(0).genome;
  for (let i = 0; i < 560; i++) {
    const g = JSON.parse(JSON.stringify(base));
    g.hue = (i * 0.017) % 1;
    const extra = 1 + (i % 5);
    for (let k = 0; k < extra; k++) {
      g.segments.push({
        parent: k === 0 ? 0 : k % g.segments.length,
        kind: kinds[(i + k * 3 + Math.floor(i / 7)) % kinds.length],
        radius: 3.5 + ((i + k * 2) % 9) * 0.65,
        angle: ((i * 0.71 + k * 1.3) % 6.28) - 3.14,
        spacing: 0.6 + ((i + k) % 5) * 0.12,
        stiffness: 0.7 + ((i + k) % 4) * 0.25,
        muscle_channel: (i + k) % 4,
        muscle_gain: (((i + k) % 7) - 3) * 0.25,
        mirror: Boolean((i >> k) & 1),
        mirror_phase: (i + k) & 1 ? 1 : -1,
        repeat: 1 + ((i >> 2) % 2),
        scale: 0.75 + ((i + k) % 4) * 0.07,
        bend: (((i + k) % 5) - 2) * 0.15,
        radial: 1,
        repeat_on: false,
      });
    }
    w.spawn(g, 60 + ((i * 53) % 1280), 60 + ((i * 37) % 780));
  }
  w.step(2);
  const count = w.creatures.count;
  const spCount = w.species().filter((s) => s.population > 0).length;
  const bytes = w.snapshot();
  w.destroy();
  return { bytes, count, spCount };
}

const h = await startHarness({ bin: BIN, workDir: WORK, name: "r2safety" });
try {
  // --- B1a: World past 512 living species round-trips cleanly ---
  const many = await buildManySpeciesSnapshot();
  if (many.spCount <= 512) throw new Error(`Expected >512 living species in B1a setup, got ${many.spCount}`);
  const curLife = fs.readFileSync(path.join(h.dataDir, "current"), "utf8").trim();
  const saveDir = path.join(h.dataDir, "saves", curLife);
  fs.mkdirSync(saveDir, { recursive: true });
  fs.writeFileSync(path.join(saveDir, "latest.bin"), many.bytes);

  const tab = await h.openTab(h.playUrl);
  await tab.setViewport(960, 600);
  await waitFor(
    "B1a >512 species snapshot opened in browser",
    () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 500`),
    20000,
  );
  console.log(`PASS B1a world past 512 species (${many.spCount} species, ${many.count} creatures) restored cleanly`);

  // --- B1b: Second evo.onSave throws; evo.keep/evo.kept persists extras ---
  const b1b = await tab.eval(`(async () => {
    const w = document.getElementById("game-frame").contentWindow;
    const mod = await w.eval('import("/bridge/evo.js")');
    let secondThrew = false;
    try { mod.evo.onSave(() => "overwrite"); } catch { secondThrew = true; }
    mod.evo.keep("r2score", { best: 77, label: "reef" });
    w.postMessage({ type: "evo:save-request" }, location.origin);
    return { secondThrew };
  })()`);
  if (!b1b.secondThrew) throw new Error("Expected second evo.onSave registration to throw");
  await sleep(600);
  await tab.send("Page.reload", {});
  await waitFor(
    "B1b world reloaded after evo.keep save",
    () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 500`),
    15000,
  );
  const keptScore = await tab.eval(`(async () => {
    const w = document.getElementById("game-frame").contentWindow;
    const mod = await w.eval('import("/bridge/evo.js")');
    return mod.evo.kept("r2score");
  })()`);
  if (!keptScore || keptScore.best !== 77) throw new Error(`evo.kept failed after reload: ${JSON.stringify(keptScore)}`);
  console.log("PASS B1b second evo.onSave rejected and evo.keep/evo.kept survived save/restore");

  // --- B1c: Failed GET /api/save (HTTP 500) stops without blank world or overwriting latest.bin ---
  const goodLatestBytes = fs.readFileSync(path.join(saveDir, "latest.bin"));
  const goodSize = goodLatestBytes.byteLength;
  await tab.send("Fetch.enable", { patterns: [{ urlPattern: "*/api/save*", requestStage: "Request" }] });
  let failLoadOnce = true;
  tab.ws.addEventListener("message", (ev) => {
    const m = JSON.parse(ev.data.toString());
    if (m.method === "Fetch.requestPaused") {
      const { requestId, request } = m.params;
      if (failLoadOnce && request.method === "GET") {
        failLoadOnce = false;
        void tab.send("Fetch.fulfillRequest", { requestId, responseCode: 500, body: Buffer.from("db error").toString("base64") }).catch(() => {});
      } else {
        void tab.send("Fetch.continueRequest", { requestId }).catch(() => {});
      }
    }
  });
  await tab.send("Page.reload", {});
  await waitFor(
    "B1c cannot-open screen shown on HTTP 500 load",
    () => tab.eval(`(() => {
      const doc = document.getElementById("game-frame")?.contentDocument;
      const el = doc?.getElementById("cannot-open");
      return Boolean(el && !el.hidden && (doc.getElementById("cannot-open-msg")?.textContent || "").length > 10);
    })()`),
    15000,
  );
  await sleep(600);
  if (fs.statSync(path.join(saveDir, "latest.bin")).size !== goodSize) {
    throw new Error("B1c failed: latest.bin was overwritten after load 500!");
  }
  await tab.send("Fetch.disable");
  console.log("PASS B1c HTTP 500 on load showed cannot-open screen and preserved latest.bin untouched");

  // --- B1d: Damaged latest.bin with good previous.bin restores previous; both damaged stops cleanly ---
  // Silence outgoing iframe pagehide autosave before corrupting files on disk.
  await tab.eval(`(() => { const w = document.getElementById("game-frame")?.contentWindow; if (w) w.fetch = () => new Promise(() => {}); })()`).catch(() => {});
  await tab.send("Page.navigate", { url: "about:blank" });
  await sleep(250);
  fs.writeFileSync(path.join(saveDir, "previous.bin"), goodLatestBytes);
  fs.writeFileSync(path.join(saveDir, "latest.bin"), Buffer.from("CORRUPT_GARBAGE_BYTES_NOT_A_SAVE"));
  await tab.send("Page.navigate", { url: `${h.playOrigin}/frame/` });
  await waitFor(
    "B1d recovered from good previous.bin",
    () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 500`),
    15000,
  );
  await tab.eval(`(() => { const w = document.getElementById("game-frame")?.contentWindow; if (w) w.fetch = () => new Promise(() => {}); })()`).catch(() => {});
  await tab.send("Page.navigate", { url: "about:blank" });
  await sleep(250);
  fs.writeFileSync(path.join(saveDir, "latest.bin"), Buffer.from("CORRUPT_LATEST"));
  fs.writeFileSync(path.join(saveDir, "previous.bin"), Buffer.from("CORRUPT_PREVIOUS"));
  await tab.send("Page.navigate", { url: `${h.playOrigin}/frame/` });
  await waitFor(
    "B1d both damaged shows cannot-open and does not overwrite",
    () => tab.eval(`(() => {
      const el = document.getElementById("game-frame")?.contentDocument?.getElementById("cannot-open");
      return Boolean(el && !el.hidden);
    })()`),
    15000,
  );
  await sleep(500);
  if (fs.readFileSync(path.join(saveDir, "latest.bin"), "utf8") !== "CORRUPT_LATEST") {
    throw new Error("B1d failed: damaged latest.bin was overwritten with a blank world!");
  }
  // Restore good latest.bin for subsequent tests.
  fs.writeFileSync(path.join(saveDir, "latest.bin"), goodLatestBytes);
  await tab.send("Page.reload", {});
  await waitFor("restored good world", () => tab.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 500`), 15000);
  console.log("PASS B1d damaged latest recovered previous.bin, and double-damaged stopped without overwriting");

  // --- S5: Real save failures show kernel saveError quietly at coil without blocking play, and clear on success ---
  fs.chmodSync(saveDir, 0o555);
  try {
    await tab.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:save-request" }, location.origin)`);
    await waitFor(
      "S5 saveError notice shown quietly at coil",
      () => tab.eval(`(() => {
        const note = document.getElementById("save-error-note");
        return Boolean(note && note.getAttribute("role") === "status" && (note.textContent || "").trim().length > 8 && window.__evolutioFrame.coilState === "resting");
      })()`),
      10000,
    );
    const s5Text = await tab.eval(`document.getElementById("save-error-note").textContent.trim()`);
    const s5t0 = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.time`);
    await sleep(300);
    const s5t1 = await tab.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.time`);
    if (!(s5t1 > s5t0)) throw new Error(`S5 game froze while saveError was shown (${s5t0} -> ${s5t1})`);
    fs.chmodSync(saveDir, 0o755);
    await tab.eval(`document.getElementById("game-frame").contentWindow.postMessage({ type: "evo:save-request" }, location.origin)`);
    await waitFor(
      "S5 saveError cleared after real save succeeded",
      () => tab.eval(`!document.getElementById("save-error-note")`),
      10000,
    );
    console.log(`PASS S5 quiet saveError notice shown ("${s5Text}") without blocking play and cleared once saves succeeded`);
  } finally {
    try { fs.chmodSync(saveDir, 0o755); } catch {}
  }

  // --- S4: Held wish with no mind survives closing & reopening a brand-new tab + Escape dismisses no-mind ---
  await tab.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open", () => tab.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await tab.eval(`(() => {
    const inp = document.getElementById("wish-input");
    inp.value = "Make bioluminescent rain";
    inp.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor("no-mind state shown", () => tab.eval(`window.__evolutioFrame.coilState === "no-mind"`), 8000);
  // Escape dismisses no-mind back to resting while keeping wish held in kernel!
  await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape" });
  await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape" });
  await waitFor("Escape dismissed no-mind to resting", () => tab.eval(`window.__evolutioFrame.coilState === "resting"`), 5000);

  // --- S8: Second window pauses and offers takeover ---
  const tab2 = await h.openTab(`${h.playOrigin}/frame/`);
  await tab2.setViewport(960, 600);
  await waitFor(
    "S8 second window paused with lock overlay",
    () => tab2.eval(`(() => {
      const ov = document.getElementById("window-lock-overlay");
      return Boolean(ov && !ov.hidden && window.__evolutioFrame?.windowActive === false);
    })()`),
    10000,
  );
  // Verify S4 held wish also survived in the new tab (via kernel /api/held-wish)!
  const heldInTab2 = await tab2.eval(`fetch("/api/held-wish", { credentials: "same-origin" }).then(r => r.json())`);
  if (!heldInTab2 || heldInTab2.text !== "Make bioluminescent rain") {
    throw new Error(`S4 held wish did not survive into new tab: ${JSON.stringify(heldInTab2)}`);
  }
  await tab2.eval(`document.getElementById("window-lock-takeover").click()`);
  await waitFor(
    "S8 takeover activated tab2 and yielded tab1",
    async () => (await tab2.eval(`window.__evolutioFrame?.windowActive === true`)) && (await tab.eval(`window.__evolutioFrame?.windowActive === false`)),
    10000,
  );
  // Clear held wish and switch back to tab2 as primary.
  await tab2.eval(`fetch("/api/held-wish", { method: "DELETE", credentials: "same-origin" })`);
  await tab.send("Page.navigate", { url: "about:blank" });
  await waitFor("tab2 game active", () => tab2.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 500`), 15000);
  console.log("PASS S4 & S8 kernel held wish survived new tab, Escape exited no-mind, and Web Lock guarded 2nd window + takeover");

  // --- S1: Late-throwing rule (passes the 3s trial, throws later in live play) pauses itself without freezing ---
  fs.writeFileSync(
    path.join(h.dataDir, "genome/game/rules/late_crash.js"),
    `let hits = 0;\nexport default { name: "late-crash", every: 1, apply() { if (!location.pathname.startsWith("/at/") && ++hits > 20) throw new Error("boom"); } };\n`,
  );
  const s1Start = Date.now();
  await waitFor(
    "S1 failing rule loaded and then paused without freezing world",
    async () => {
      const g = await tab2.eval(`(() => {
        const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
        return g ? { active: g.activeRules, paused: g.disabledRules, time: g.time, creatures: g.creatures } : { game: "not loaded" };
      })()`);
      if (g.paused?.includes("late-crash")) return true;
      throw new Error(`last seen ${JSON.stringify(g)}`);
    },
    20000,
  );
  console.log(`S1 took ${((Date.now() - s1Start) / 1000).toFixed(1)} s`);
  const tBefore = await tab2.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.time`);
  await sleep(400);
  const tAfter = await tab2.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.time`);
  if (!(tAfter > tBefore)) throw new Error(`S1 world froze after failing rule (${tBefore} -> ${tAfter})`);
  fs.rmSync(path.join(h.dataDir, "genome/game/rules/late_crash.js"), { force: true });
  await sleep(700);
  console.log(`PASS S1 late-throwing rule paused cleanly while world kept stepping (${tBefore} -> ${tAfter})`);

  // --- S9: Broken laws.json fails trial loudly instead of silently passing ---
  const origLaws = fs.readFileSync(path.join(h.dataDir, "genome/game/laws.json"), "utf8");
  fs.writeFileSync(path.join(h.dataDir, "genome/game/laws.json"), "{ not valid json");
  await waitFor(
    "S9 broken laws.json rejected by trial",
    () => tab2.eval(`window.__evolutioFrame.coilState === "failed"`),
    20000,
  );
  fs.writeFileSync(path.join(h.dataDir, "genome/game/laws.json"), origLaws);
  await sleep(900);
  await tab2.eval(`window.__evolutioFrame.setCoilStateForTest("resting", {})`);
  console.log("PASS S9 broken laws.json rejected loudly by trial");

  // --- B2: Failed save at birth holds birth with two plain choices, and retry completes it ---
  await h.addCommandMind({ name: "Safety Mind", command: "python3", args: [mindScript], select: true });
  await tab2.send("Fetch.enable", { patterns: [{ urlPattern: "*/api/save*", requestStage: "Request" }] });
  let failSavePut = true;
  tab2.ws.addEventListener("message", (ev) => {
    const m = JSON.parse(ev.data.toString());
    if (m.method === "Fetch.requestPaused") {
      const { requestId, request } = m.params;
      if (failSavePut && request.method === "PUT" && request.url.includes("/api/save")) {
        void tab2.send("Fetch.fulfillRequest", { requestId, responseCode: 500, body: Buffer.from("disk busy").toString("base64") }).catch(() => {});
      } else {
        void tab2.send("Fetch.continueRequest", { requestId }).catch(() => {});
      }
    }
  });
  await tab2.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for B2", () => tab2.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await tab2.eval(`(() => {
    const inp = document.getElementById("wish-input");
    inp.value = "Warm the water gently";
    inp.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor(
    "B2 birth held on failed save with retry and proceed buttons",
    () => tab2.eval(`(() => {
      return window.__evolutioFrame.coilState === "save-held"
        && Boolean(document.getElementById("action-birth-retry"))
        && Boolean(document.getElementById("action-birth-proceed"));
    })()`),
    25000,
  );
  failSavePut = false;
  await tab2.send("Fetch.disable");
  const lifeBeforeRetry = await tab2.eval(`window.__evolutioFrame.currentLife`);
  await tab2.eval(`document.getElementById("action-birth-retry").click()`);
  await waitFor(
    "B2 birth completed after retry",
    () => tab2.eval(`window.__evolutioFrame.currentLife !== ${JSON.stringify(lifeBeforeRetry)} && window.__evolutioFrame.coilState === "resting"`),
    20000,
  );
  console.log("PASS B2 failed birth save entered save-held with two plain choices and completed cleanly on retry");

  // --- B3: Whole-game card swap + restart lands in resting coil, Ctrl+E works while card game has focus ---
  await tab2.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for B3", () => tab2.eval(`window.__evolutioFrame.coilState === "open"`), 5000);
  await tab2.eval(`(() => {
    const inp = document.getElementById("wish-input");
    inp.value = "card-genre-swap";
    inp.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor(
    "B3 card game born",
    () => tab2.eval(`Boolean(document.getElementById("game-frame")?.contentDocument?.getElementById("card-title"))`),
    25000,
  );
  await tab2.send("Page.reload", {});
  await waitFor(
    "B3 card game after restart lands directly in resting coil (never stuck at blank)",
    () => tab2.eval(`(() => {
      const card = document.getElementById("game-frame")?.contentDocument?.getElementById("card-title");
      return Boolean(card) && window.__evolutioFrame?.coilState === "resting" && window.__evolutioFrame?.stage === "lit";
    })()`),
    15000,
  );
  // Focus inside the card game iframe and press Ctrl+E -> coil must open without any game code!
  await tab2.eval(`document.getElementById("game-frame").contentDocument.getElementById("draw-btn").focus()`);
  await tab2.send("Input.dispatchKeyEvent", { type: "keyDown", key: "e", code: "KeyE", modifiers: 2 });
  await tab2.send("Input.dispatchKeyEvent", { type: "keyUp", key: "e", code: "KeyE", modifiers: 2 });
  await waitFor(
    "B3 Ctrl+E opened coil from inside standalone card game with Lineage and Minds",
    () => tab2.eval(`window.__evolutioFrame.coilState === "open" && Boolean(document.getElementById("action-lineage")) && Boolean(document.getElementById("action-minds"))`),
    5000,
  );
  await tab2.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape" });
  await tab2.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape" });
  await waitFor("B3 Escape closed coil cleanly", () => tab2.eval(`window.__evolutioFrame.coilState === "resting"`), 5000);
  console.log("PASS B3 standalone genre swap + restart landed in resting coil with working Ctrl+E, Escape, Lineage, and Minds");

  console.log("SUITE_R2_SAFETY PASSED (11/11).");
} finally {
  await h.cleanup();
}
