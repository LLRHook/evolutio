#!/usr/bin/env node
// Browser suite proving:
// 1. Trial waits up to 30 s for first picture, then watches 3 s from that picture:
//    - page drawing after 8 s PASSES;
//    - page that never draws FAILS with truthful measured times (30.0 s);
//    - page that errors after its first picture FAILS promptly.
// 2. Trial rejects blank/solid-black games even when hidden text (opacity:0 "Stop following") exists.
// 3. Mind's own `<say>` stays on screen across rounds/actions (not overwritten by "Thinking through the changes").
// 4. Failure never blames the player ("Try a simpler wish") and clicking "Try again" resumes saved work.

import fs from "node:fs";
import path from "node:path";
import { startHarness, waitFor, sleep } from "./_harness.mjs";

const BIN = process.argv[2];
const WORK = process.argv[3];
if (!BIN || !WORK) {
  console.error("Usage: node l5_trial_and_say.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

fs.mkdirSync(WORK, { recursive: true });
const MIND_PY = path.join(WORK, "L5_trial_mind.py");
const LOG_FILE = path.join(WORK, "L5_trial_mind_log.txt");

fs.writeFileSync(
  MIND_PY,
  `#!/usr/bin/env python3
import sys, time

prompt = sys.stdin.read()
with open(${JSON.stringify(LOG_FILE)}, "a") as f:
    f.write("=== PROMPT ===\\n" + prompt[-1200:] + "\\n")

def varied_html(tag, extra_js=""):
    return f"""<!doctype html><html><body style="margin:0;background:#111;">
<canvas id="c" width="320" height="240" style="width:100vw;height:100vh;display:block;"></canvas>
<script type="module">
import {{ evo }} from "/bridge/evo.js";
const c = document.getElementById("c");
const ctx = c.getContext("2d");
function drawVaried() {{
  ctx.fillStyle = "#18332f";
  ctx.fillRect(0, 0, c.width, c.height);
  ctx.fillStyle = "#b9f3da";
  ctx.beginPath();
  ctx.arc(160, 120, 48, 0, Math.PI * 2);
  ctx.fill();
  document.documentElement.dataset.testTag = "{tag}";
}}
{extra_js}
</script></body></html>"""

if "wish-delayed-8s" in prompt:
    html = varied_html("delayed-8s", """
setTimeout(() => {
  drawVaried();
  function loop() { requestAnimationFrame(loop); }
  requestAnimationFrame(loop);
}, 8000);
""")
    print('<say>Growing slowly before the first light appears.</say>')
    print('<write path="game/index.html">')
    print(html)
    print('</write>')
    print('<done title="Delayed 8s">Drew its first picture after 8 seconds.</done>')

elif "wish-never-draws" in prompt:
    if "<try failed>" in prompt:
        # Once the truthful 30s timeout reached the mind, fix it so we don't wait 4x30s!
        html = varied_html("recovered-after-never", """
drawVaried();
function loop() { requestAnimationFrame(loop); }
requestAnimationFrame(loop);
""")
        print('<write path="game/index.html">')
        print(html)
        print('</write>')
        print('<done title="Recovered">Drew a visible picture after timeout feedback.</done>')
    else:
        html = """<!doctype html><html><body style="margin:0;background:#000;">
<canvas id="c" width="320" height="240" style="width:100vw;height:100vh;display:block;"></canvas>
<div style="opacity:0;pointer-events:none;">Stop following</div>
<script>
// Solid black canvas + hidden opacity:0 button text -> must FAIL as blank/uniform!
const c = document.getElementById("c");
const ctx = c.getContext("2d");
function loop() {
  ctx.fillStyle = "#000000";
  ctx.fillRect(0, 0, c.width, c.height);
  requestAnimationFrame(loop);
}
requestAnimationFrame(loop);
</script></body></html>"""
        print('<write path="game/index.html">')
        print(html)
        print('</write>')
        print('<done title="Blank black">Only drew solid black with hidden text.</done>')

elif "wish-error-after-picture" in prompt:
    html = varied_html("error-after-pic", """
drawVaried();
let frames = 0;
function loop() {
  frames++;
  requestAnimationFrame(loop);
}
requestAnimationFrame(loop);
setTimeout(() => { throw new Error("Crash after first picture"); }, 900);
""")
    print('<write path="game/index.html">')
    print(html)
    print('</write>')
    print('<done title="Crash after picture">Crashes 0.9s after first picture.</done>')

elif "wish-say-and-resume" in prompt:
    if "<resume>" in prompt:
        if "PARTIAL_MARKER_77" in prompt:
            html = varied_html("resumed-ok", """
drawVaried();
function loop() { requestAnimationFrame(loop); }
requestAnimationFrame(loop);
""")
            print('<write path="game/index.html">')
            print(html)
            print('</write>')
            print('<done title="Resumed cleanly">Continued from saved work.</done>')
        else:
            print('<read path="game/partial_note.txt"/>')
    elif "Round1Done" in prompt:
        # Pause briefly so browser checks #say-line during round 2 before failing!
        time.sleep(1.0)
        html = """<!doctype html><html><body><script>throw new Error("Still needs resume fix");</script></body></html>"""
        print('<write path="game/index.html">')
        print(html)
        print('</write>')
        print('<done title="Broken attempt">Needs another pass.</done>')
    else:
        print('<say>Dimming the lamp and teaching them to fear your hand.</say>')
        print('<write path="game/partial_note.txt">')
        print('PARTIAL_MARKER_77 Round1Done')
        print('</write>')
        print('<read path="game/partial_note.txt"/>')
`,
);

const h = await startHarness({ bin: BIN, workDir: WORK, name: "l5-trial-say" });

try {
  await h.addCommandMind({
    name: "Trial Mind",
    command: "python3",
    args: [MIND_PY],
    select: true,
  });

  const play = await h.openTab(h.playUrl);
  await play.setViewport(1100, 760);
  await waitFor("frame ready", () => play.eval(`Boolean(window.__evolutioFrame)`));

  async function submitViaCoil(text) {
    await play.eval(`(() => {
      const d = document.getElementById("action-dismiss");
      if (d) d.click();
    })()`);
    await sleep(60);
    await play.eval(`(() => {
      const o = document.getElementById("coil-open-btn");
      if (o) o.click();
    })()`);
    await waitFor("wish-input", () => play.eval(`Boolean(document.getElementById("wish-input"))`), 8000, 100);
    await play.eval(`(() => {
      const inp = document.getElementById("wish-input");
      inp.value = ${JSON.stringify(text)};
      inp.dispatchEvent(new Event("input", { bubbles: true }));
      document.getElementById("coil-form").requestSubmit();
    })()`);
  }

  const getStatus = () => play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  const getTag = () =>
    play.eval(`(() => {
      const f = document.getElementById("game-frame");
      return f && f.contentDocument ? f.contentDocument.documentElement.dataset.testTag || "" : "";
    })()`);

  // === 1. Page that draws its first picture after 8 s MUST PASS ===
  const life0 = (await getStatus()).life;
  const t8Start = Date.now();
  await submitViaCoil("wish-delayed-8s");
  const life1 = await waitFor(
    "delayed 8s game born",
    async () => {
      const st = await getStatus();
      return st.life !== life0 && st.wish === null ? st.life : null;
    },
    30000,
    250,
  );
  const t8Elapsed = Date.now() - t8Start;
  if (t8Elapsed < 10000) {
    throw new Error(`Expected >= 11s (8s wait + 3s watch) for delayed-8s game, finished in ${t8Elapsed}ms`);
  }
  await waitFor("delayed-8s live tag", async () => (await getTag()) === "delayed-8s", 12000, 200);
  console.log(`PASS 1/4 page drawing after 8 s passed trial (${Math.round(t8Elapsed / 1000)}s):`, life1);

  // === 2. Blank solid-black canvas with hidden opacity:0 "Stop following" text MUST FAIL after ~30 s with truthful measured time ===
  await submitViaCoil("wish-never-draws");
  const life2 = await waitFor(
    "recovered after blank/never-draws rejection",
    async () => {
      const st = await getStatus();
      return st.life !== life1 && st.wish === null ? st.life : null;
    },
    55000,
    300,
  );
  const mindLogAfterBlank = fs.readFileSync(LOG_FILE, "utf8");
  if (!mindLogAfterBlank.includes("never drew a varied visible picture after waiting 30.")) {
    throw new Error(`Expected truthful 30s measured no-picture failure in mind feedback, got:\n${mindLogAfterBlank.slice(-800)}`);
  }
  console.log("PASS 2/4 solid-black canvas + hidden opacity:0 text rejected after 30 s with measured times, then repaired:", life2);

  // === 3. Page that draws first picture, then errors 0.9 s later during the 3 s watch MUST FAIL ===
  await submitViaCoil("wish-error-after-picture");
  await waitFor(
    "error-after-picture wish failed",
    () => play.eval(`window.__evolutioFrame.coilState === "failed"`),
    25000,
    200,
  );
  const stAfterCrash = await getStatus();
  if (stAfterCrash.life !== life2) {
    throw new Error("Crash-after-picture candidate should not have been born!");
  }
  const failTextAfterCrash = await play.eval(`document.getElementById("say-line")?.textContent?.trim() || ""`);
  if (failTextAfterCrash.toLowerCase().includes("simpler wish")) {
    throw new Error(`Failure text must not blame the player: ${failTextAfterCrash}`);
  }
  const mindLogAfterCrash = fs.readFileSync(LOG_FILE, "utf8");
  if (!mindLogAfterCrash.includes("Crash after first picture")) {
    throw new Error("Post-picture script error did not reach the mind");
  }
  console.log("PASS 3/4 page that errors after first picture failed promptly; failure text:", failTextAfterCrash);

  // === 4. Mind's own <say> stays on screen across rounds/actions + Try again resumes from saved work ===
  await submitViaCoil("wish-say-and-resume");
  await waitFor(
    "mind real sentence appears in #say-line",
    () => play.eval(`(document.getElementById("say-line")?.textContent || "").includes("Dimming the lamp")`),
    10000,
    80,
  );
  // Sample #say-line repeatedly across round 2 (which sleeps 1s) to prove it is NOT overwritten!
  let sawOverwrite = null;
  for (let i = 0; i < 8; i++) {
    await sleep(120);
    const txt = await play.eval(`document.getElementById("say-line")?.textContent?.trim() || ""`);
    const st = await play.eval(`window.__evolutioFrame.coilState`);
    if (st === "working" && !txt.includes("Dimming the lamp")) {
      sawOverwrite = txt;
      break;
    }
  }
  if (sawOverwrite) {
    throw new Error(`Mind's own <say> was overwritten while working by: ${JSON.stringify(sawOverwrite)}`);
  }

  await waitFor(
    "attempt 1 failed cleanly",
    () => play.eval(`window.__evolutioFrame.coilState === "failed"`),
    20000,
    200,
  );
  const attempt1Fail = await play.eval(`document.getElementById("say-line")?.textContent?.trim() || ""`);
  if (attempt1Fail.toLowerCase().includes("simpler wish")) {
    throw new Error(`Attempt 1 failure blamed player: ${attempt1Fail}`);
  }

  // Click "Try again" (#action-retry) -> must continue from saved work (game/partial_note.txt)!
  await play.eval(`document.getElementById("action-retry").click()`);
  const life3 = await waitFor(
    "Try again resumed from saved work and birthed",
    async () => {
      const st = await getStatus();
      return st.life !== life2 && st.wish === null ? st.life : null;
    },
    20000,
    200,
  );
  await waitFor("resumed-ok live tag", async () => (await getTag()) === "resumed-ok", 8000, 150);
  const finalLog = fs.readFileSync(LOG_FILE, "utf8");
  if (!finalLog.includes("<resume>") || !finalLog.includes("PARTIAL_MARKER_77")) {
    throw new Error("Try again did not resume from saved partial files and history");
  }
  console.log("PASS 4/4 mind <say> preserved across rounds & Try again resumed saved work:", life3);
  console.log("L5_TRIAL_AND_SAY PASSED (4/4).");
} finally {
  await h.cleanup();
}
