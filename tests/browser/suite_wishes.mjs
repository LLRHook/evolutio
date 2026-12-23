// Browser acceptance suite 2: every coil state, wish made with no mind connected then sent
// automatically once a mind is set up, asking/answering, and a law-change wish keeping the
// exact same creature IDs alive before and after.
import fs from "node:fs";
import path from "node:path";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const BIN = path.resolve(process.argv[2] || "");
const WORK = path.resolve(process.argv[3] || "");
if (!BIN || !WORK) {
  console.error("Usage: node suite_wishes.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

const mindScript = path.join(WORK, "L4-wishes-mind.py");
fs.mkdirSync(WORK, { recursive: true });
fs.writeFileSync(
  mindScript,
  `import sys
prompt = sys.stdin.read()

if "no-mind-first-wish" in prompt:
    print('<say>Warming the water as you wished.</say>')
    print('<change path="game/laws.json">')
    print('<old>')
    print('  "temperature": 1.0,')
    print('</old>')
    print('<new>')
    print('  "temperature": 1.15,')
    print('</new>')
    print('</change>')
    print('<done title="Warmer water">The water is slightly warmer now.</done>')
elif "law-change-keep-creatures" in prompt:
    print('<say>Shifting the water drag gently.</say>')
    print('<change path="game/laws.json">')
    print('<old>')
    print('  "water_drag": 0.052,')
    print('</old>')
    print('<new>')
    print('  "water_drag": 0.041,')
    print('</new>')
    print('</change>')
    print('<done title="Lighter water">The water flows with less drag.</done>')
elif "ask-then-done" in prompt:
    if "<answer>" in prompt:
        print('<say>Applying your chosen tint.</say>')
        print('<change path="game/laws.json">')
        print('<old>')
        print('  "light_contrast": 0.86,')
        print('</old>')
        print('<new>')
        print('  "light_contrast": 0.72,')
        print('</new>')
        print('</change>')
        print('<done title="Softer light">The light oases are gentler now.</done>')
    else:
        print('<ask>Should the light be softer or brighter?</ask>')
elif "finished-while-away" in prompt:
    import time
    time.sleep(3)
    print('<write path="game/away.txt">done</write>')
    print('<done title="Made while away">A note.</done>')
elif "closes-the-page" in prompt:
    print('<write path="game/main.js">')
    print('if (location.pathname.startsWith("/at/")) top.location.href = "about:blank";')
    print('</write>')
    print('<done title="Closes the page">A note.</done>')
elif "always-fail-wish" in prompt:
    print('<say>Trying an invalid edit.</say>')
    print('<write path="game/main.js">')
    print('throw new Error("deliberate failure for test");')
    print('</write>')
    print('<done title="Broken">Breaks intentionally.</done>')
else:
    print('<say>No-op change.</say>')
    print('<done title="Quiet">Kept everything calm.</done>')
`,
);

const h = await startHarness({ bin: BIN, workDir: WORK, name: "wishes" });
try {
  const play = await h.openTab(h.playUrl);
  await play.setViewport(960, 600);
  await waitFor("frame booted", async () => (await play.eval("location.pathname")) === "/frame/");
  await waitFor(
    "game booted",
    async () => await play.eval(`Boolean(document.getElementById("game-frame")?.contentWindow?.__evolutioGame)`),
  );

  // 1. Make a wish from blank field with NO mind connected!
  // It should wake the cell, keep the player's words, enter "no-mind" state, and send automatically once a mind connects.
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "no-mind-first-wish";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor("coil entered no-mind state", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "no-mind");
  const life0 = await play.eval(`window.__evolutioFrame.currentLife`);
  console.log("PASS 1/7 wish made with no mind connected held safely in no-mind state");

  // Connect the mind via Keeper API -> kernel emits SSE status -> frame automatically sends held wish!
  await h.addCommandMind({
    name: "Wishes Scripted Mind",
    command: "python3",
    args: [mindScript],
    select: true,
  });

  const life1 = await waitFor(
    "held wish auto-sent and born after connecting mind",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return st.life !== life0 && st.wish === null ? st.life : null;
    },
    25000,
  );
  await waitFor(
    "temperature law updated to 1.15",
    async () =>
      await play.eval(`(() => {
        const l = document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.laws;
        return l && Math.abs(l.temperature - 1.15) < 0.02;
      })()`),
    10000,
  );
  console.log("PASS 2/7 held wish automatically sent and born once mind connected:", life1);

  // 2. Law-change wish: SAME creatures alive before and after (compare real Vita creature IDs)!
  await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.fastForward(4000)`);
  const beforeIds = await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.creatureIds`);
  if (!beforeIds || beforeIds.length < 15) {
    throw new Error(`Expected >=15 creatures before law change, got ${beforeIds?.length}`);
  }

  // Open coil with keyboard Ctrl+E, check quiet actions, and submit law-change wish!
  await play.send("Input.dispatchKeyEvent", {
    type: "rawKeyDown",
    key: "e",
    code: "KeyE",
    windowsVirtualKeyCode: 69,
    modifiers: 2,
  });
  await play.send("Input.dispatchKeyEvent", {
    type: "keyUp",
    key: "e",
    code: "KeyE",
    windowsVirtualKeyCode: 69,
    modifiers: 2,
  });
  await waitFor("coil opened via Ctrl+E", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "open");
  const actionLabels = await play.eval(`Array.from(document.querySelectorAll(".coil-actions .quiet-btn")).map(b => b.textContent.trim())`);
  for (const expected of ["Three versions", "Lineage", "Slower", "Faster", "Minds"]) {
    if (!actionLabels.includes(expected)) {
      throw new Error(`Missing quiet action "${expected}" in ${JSON.stringify(actionLabels)}`);
    }
  }

  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "law-change-keep-creatures";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);

  const life2 = await waitFor(
    "law-change wish born",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return st.life !== life1 && st.wish === null ? st.life : null;
    },
    35000,
  );
  await waitFor(
    "new game loaded with water_drag 0.041",
    async () =>
      await play.eval(`(() => {
        const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
        return g && g.laws && Math.abs(g.laws.water_drag - 0.041) < 0.002;
      })()`),
    10000,
  );
  const afterIds = await play.eval(`document.getElementById("game-frame").contentWindow.__evolutioGame.creatureIds`);
  const beforeSet = new Set(beforeIds);
  const overlap = afterIds.filter((id) => beforeSet.has(id)).length;
  const overlapRatio = overlap / Math.max(1, Math.min(beforeIds.length, afterIds.length));
  if (overlapRatio < 0.85) {
    throw new Error(`Expected same creatures alive before and after law change, overlap ${overlap}/${beforeIds.length}`);
  }
  console.log(`PASS 3/7 law change kept same creatures alive (${overlap}/${beforeIds.length} matching IDs, life ${life2})`);

  // 3. Asking state (mind asks a question -> player answers -> born)
  await play.eval(`(() => {
    document.getElementById("coil-open-btn")?.click();
  })()`);
  await waitFor("coil open", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "open");
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "ask-then-done";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor("coil asking state", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "asking", 15000);
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "Softer please";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor(
    "asking wish completed and born",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return st.life !== life2 && st.wish === null ? st.life : null;
    },
    25000,
  );
  console.log("PASS 4/7 coil asking state answered and wish born");

  // 4. Failed state + stirring + waiting-hidden + limit state!
  // Wait for the newly born game iframe to settle and send evo:suggest from the active game (S7).
  await waitFor(
    "coil resting after ask-then-done birth",
    async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "resting",
    10000,
  );
  await play.eval(`(() => {
    const gw = document.getElementById("game-frame").contentWindow;
    window.dispatchEvent(new MessageEvent("message", {
      origin: location.origin,
      source: gw,
      data: { type: "evo:suggest", wishes: ["Let the hunters see in the dark", "Give prey camouflage"] },
    }));
  })()`);
  await waitFor("coil stirring state", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "stirring");
  await play.eval(`document.getElementById("action-dismiss").click()`);
  await waitFor("coil back to resting", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "resting");

  // Trigger real limit state by lowering hourly limit to 0 in Keeper!
  await h.setLimits({
    mind_calls_per_hour: 0,
    rounds_per_wish: 24,
    ask_per_hour: 60,
    ask_max_chars: 16000,
    command_timeout_secs: 120,
  });
  await play.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for limit check", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "open");
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "should hit limit";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor("coil limit state", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "limit", 10000);
  await play.eval(`document.getElementById("action-dismiss").click()`);

  // Restore limit and trigger real failed state + verify waiting-hidden state renders cleanly.
  await h.setLimits({
    mind_calls_per_hour: 200,
    rounds_per_wish: 24,
    ask_per_hour: 60,
    ask_max_chars: 16000,
    command_timeout_secs: 120,
  });
  await play.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for fail check", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "open");
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "always-fail-wish";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor("coil failed state", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "failed", 30000);
  await play.eval(`window.__evolutioFrame.setCoilStateForTest("waiting-hidden")`);
  const hiddenMsg = await play.eval(`document.getElementById("say-line")?.textContent || ""`);
  if (!hiddenMsg.toLowerCase().includes("window")) {
    throw new Error(`Unexpected waiting-hidden message: ${hiddenMsg}`);
  }
  console.log("PASS 5/7 stirring, limit, failed, and waiting-hidden coil states verified");

  // A version that is finished while the player is in Keeper waits for them. It must neither be
  // lost nor pull them back into the game.
  const gameAt = await play.eval(`location.origin + location.pathname`);
  await play.eval(`(async () => { const { evo } = await import("/bridge/evo.js"); await evo.wish("finished-while-away", {}); })()`);
  await play.send("Page.navigate", { url: h.keeperUrl });
  await sleep(14000);
  const where = await play.eval(`location.origin`);
  if (where !== new URL(h.keeperUrl).origin) throw new Error(`the player was taken out of Keeper to ${where}`);
  await play.send("Page.navigate", { url: gameAt });
  await waitFor("the finished version is born after the return", () => play.eval(`fetch("/api/lives").then((r) => r.json()).then((l) => l.some((x) => x.title === "Made while away" && x.fate === "born"))`), 30000);
  console.log("PASS 6/7 a version finished while the player was in Keeper waited for them and was born");

  // A version that makes the page go away, as a crash does, is not tried for ever.
  let lost = 0;
  const lifeBefore = await play.eval(`fetch("/api/status").then((r) => r.json()).then((s) => s.life)`);
  await play.eval(`(async () => { const { evo } = await import("/bridge/evo.js"); await evo.wish("closes-the-page", {}); })()`);
  await waitFor("the version is given up", async () => {
    if ((await play.eval("location.href")) === "about:blank") {
      lost += 1;
      await sleep(3500);
      await play.send("Page.navigate", { url: gameAt });
      await sleep(1000);
    }
    const st = await play.eval(`fetch("/api/status").then((r) => r.json())`).catch(() => null);
    return st && st.life && !st.wish;
  }, 90000);
  const lifeAfter = await play.eval(`fetch("/api/status").then((r) => r.json()).then((s) => s.life)`);
  if (lost < 1 || lost > 3 || lifeAfter !== lifeBefore) throw new Error(`the page was lost ${lost} times, version ${lifeAfter}`);
  await waitFor("the player is told why", () => play.eval(`(document.getElementById("coil-root")?.innerText || "").includes("closed each time")`), 10000);
  console.log(`PASS 7/7 a version that closes the page was given up after ${lost} tries, and the player was told why`);
  console.log("SUITE_WISHES PASSED (7/7).");
} finally {
  fs.rmSync(mindScript, { force: true });
  await h.cleanup();
}
