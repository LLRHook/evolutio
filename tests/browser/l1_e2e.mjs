// Adapted L1 end-to-end browser verification against the new Evolutio game & coil frame.
// Preserves all L1 scenarios (B10, good wish, trial repair + save carry-over, B2 missing import/script,
// hopeless wish, B5a broken frame automatic rollback, litter of 3, return + branch, B18 cookie flood).
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { CdpClient, sleep, waitFor } from "./_harness.mjs";

const BIN = process.argv[2] ? path.resolve(process.argv[2]) : "";
const EVIDENCE_DIR = process.argv[3] ? path.resolve(process.argv[3]) : "";
if (!BIN || !EVIDENCE_DIR) {
  console.error("Usage: node l1_e2e.mjs <evolutio-bin> <evidence-dir>");
  process.exit(2);
}

const DATA_DIR = path.join(EVIDENCE_DIR, "L4-l1e2e-data");
const CHROME_PROFILE = path.join(EVIDENCE_DIR, "L4-l1e2e-chrome");
const MIND_SCRIPT = path.join(EVIDENCE_DIR, "L4-l1e2e-mind.py");
const MIND_FEEDBACK_LOG = path.join(EVIDENCE_DIR, "L4-l1e2e-mind-feedback.log");

fs.rmSync(DATA_DIR, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
fs.rmSync(CHROME_PROFILE, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
fs.rmSync(MIND_FEEDBACK_LOG, { force: true });
fs.mkdirSync(DATA_DIR, { recursive: true });
fs.mkdirSync(CHROME_PROFILE, { recursive: true });

fs.writeFileSync(
  MIND_SCRIPT,
  `import sys, re

prompt = sys.stdin.read()
if "<try failed>" in prompt:
    with open(${JSON.stringify(MIND_FEEDBACK_LOG)}, "a") as fh:
        fh.write(prompt[prompt.rfind("<try failed>"):] + "\\n---\\n")

def valid_game_js(tag, color):
    return f'''import {{ evo }} from "/bridge/evo.js";
document.documentElement.dataset.evoVersion = "{tag}";
const canvas = document.getElementById("field");
const ctx = canvas.getContext("2d");
canvas.width = 320;
canvas.height = 240;
let worldTag = "{tag}";
(async () => {{
  const saved = await evo.load();
  if (saved) {{
    try {{
      const obj = JSON.parse(new TextDecoder().decode(saved));
      if (obj && obj.carry) document.documentElement.dataset.evoCarry = obj.carry;
    }} catch {{}}
  }}
}})();
evo.onSave(() => ({{ version: worldTag, carry: "WORLD-CARRIED-FROM-" + worldTag }}));
if (window.parent && window.parent !== window) {{
  window.parent.postMessage({{ type: "evo:stage", stage: "lit" }}, location.origin);
}}
function draw() {{
  ctx.fillStyle = "{color}";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.fillStyle = "#B9F3DA";
  ctx.beginPath();
  ctx.arc(160, 120, 40, 0, Math.PI * 2);
  ctx.fill();
  requestAnimationFrame(draw);
}}
requestAnimationFrame(draw);
'''

if "Say hello." in prompt:
    print("Hello from scripted mind!")
elif "blank-missing-import" in prompt:
    print('<say>Trying missing import.</say>')
    print('<write path="game/main.js">')
    print('import "./does-not-exist-module.js";')
    print('</write>')
    print('<done title="Missing import">Broken import.</done>')
elif "blank-missing-script" in prompt:
    print('<say>Trying missing script tag.</say>')
    print('<write path="game/index.html">')
    print('<!doctype html><html><head><meta charset="utf-8"></head><body><script src="./missing-file.js"></script></body></html>')
    print('</write>')
    print('<done title="Missing script">Missing script.</done>')
elif "hopeless-wish" in prompt:
    print('<say>Trying a hopeless change.</say>')
    print('<write path="game/main.js">')
    print('throw new Error("hopeless boom");')
    print('</write>')
    print('<done title="Hopeless">Always breaks.</done>')
elif "repair-wish" in prompt:
    if "<try failed>" in prompt and "intentional trial crash" in prompt:
        print('<say>Repairing the broken game.</say>')
        print('<write path="game/main.js">')
        print(valid_game_js("repaired-2", "#0B3F5E"))
        print('</write>')
        print('<done title="Repaired wish">Fixed the crash after trial feedback.</done>')
    else:
        print('<say>Attempting first draft.</say>')
        print('<write path="game/main.js">')
        print('throw new Error("intentional trial crash");')
        print('</write>')
        print('<done title="Broken draft">First draft.</done>')
elif "broken-frame-wish" in prompt:
    print('<say>Updating the frame.</say>')
    print('<write path="frame/main.js">')
    print('''import { evo } from "/bridge/evo.js";
function tick() { requestAnimationFrame(tick); }
requestAnimationFrame(tick);
if (!evo.trial) {
  document.body.dataset.brokenFrame = "1";
}
''')
    print('</write>')
    print('<done title="Broken frame">Changed the frame.</done>')
elif "litter-wish" in prompt:
    m = re.search(r"variant (\\d+) of 3", prompt)
    idx = m.group(1) if m else "1"
    colors = {"1": "#1E4D2B", "2": "#3A2A6B", "3": "#7A2E0E"}
    print(f'<say>Growing variant {idx}.</say>')
    print('<write path="game/main.js">')
    print(valid_game_js(f"litter-{idx}", colors.get(idx, "#3A2A6B")))
    print('</write>')
    print(f'<done title="Variant {idx}">Litter variant {idx}.</done>')
elif "branch-wish" in prompt:
    print('<say>Growing a new branch.</say>')
    print('<write path="game/main.js">')
    print(valid_game_js("branch-after-return", "#7A2E0E"))
    print('</write>')
    print('<done title="New branch">Branched from an earlier life.</done>')
else:
    print('<say>Making the world glow mint.</say>')
    print('<write path="game/main.js">')
    print(valid_game_js("good-1", "#5B1033"))
    print('</write>')
    print('<done title="Mint glow">Added a calm mint glow.</done>')
`,
);

const serverProc = spawn(BIN, ["serve", "--data", DATA_DIR], {
  env: { ...process.env, EVOLUTIO_NO_KEYCHAIN: "1", RUST_LOG: "info" },
  stdio: ["ignore", "pipe", "pipe"],
});

let chromeProc = null;
const serverLogs = [];

async function cleanup() {
  if (chromeProc && !chromeProc.killed) chromeProc.kill("SIGTERM");
  if (serverProc && !serverProc.killed) serverProc.kill("SIGTERM");
  await sleep(150);
  fs.rmSync(CHROME_PROFILE, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.rmSync(DATA_DIR, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.rmSync(MIND_SCRIPT, { force: true });
  fs.rmSync(MIND_FEEDBACK_LOG, { force: true });
}

try {
  let playUrl = "";
  let keeperUrl = "";
  serverProc.stdout.on("data", (d) => {
    const s = d.toString();
    serverLogs.push(s);
    for (const line of s.split("\n")) {
      if (line.startsWith("Play:")) playUrl = line.replace("Play:", "").trim();
      if (line.startsWith("Keeper:")) keeperUrl = line.replace("Keeper:", "").trim();
    }
  });
  serverProc.stderr.on("data", (d) => serverLogs.push(d.toString()));

  await waitFor("evolutio serve URLs", () => playUrl && keeperUrl, 15000, 100);
  const keeperOrigin = new URL(keeperUrl).origin;

  chromeProc = spawn(
    "/usr/bin/chromium",
    [
      "--headless=new",
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--enable-webgl",
      "--ignore-gpu-blocklist",
      "--use-gl=angle",
      "--use-angle=swiftshader-webgl",
      "--enable-unsafe-swiftshader",
      "--remote-debugging-port=0",
      `--user-data-dir=${CHROME_PROFILE}`,
      "about:blank",
    ],
    { stdio: ["ignore", "pipe", "pipe"] },
  );

  let cdpPort = 0;
  chromeProc.stderr.on("data", (d) => {
    const m = d.toString().match(/DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)\//);
    if (m) cdpPort = Number(m[1]);
  });
  await waitFor("Chromium CDP port", () => cdpPort > 0, 15000, 100);

  async function openTab(url) {
    const res = await fetch(`http://127.0.0.1:${cdpPort}/json/new?${encodeURIComponent(url)}`, {
      method: "PUT",
    });
    const target = await res.json();
    const cdp = new CdpClient(target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    return cdp;
  }

  const keeper = await openTab(keeperUrl);
  await waitFor(
    "keeper /minds loaded and script ready",
    async () =>
      (await keeper.eval(
        `location.pathname === "/minds" && Boolean(sessionStorage.getItem("evo_keeper_token")) && Boolean(document.getElementById("open-other-btn"))`,
      )) === true,
  );
  if ((await keeper.eval("document.cookie")) !== "") throw new Error("Keeper must not set cookies");

  // B10 exact empty-string argument preservation via the Other (advanced) path
  await keeper.eval(`(() => {
    document.getElementById("open-other-btn").click();
    document.querySelector('[data-kind-choice="command"]').click();
    document.getElementById("mind-name").value = "Preset Arg Check";
    document.getElementById("mind-command").value = "echo";
    document.getElementById("mind-args").value = '--tools\\n""\\n--strict-mcp-config';
    document.getElementById("add-mind-form").requestSubmit();
  })()`);
  await waitFor("B10 preset saved", async () => {
    const list = await keeper.eval(
      `fetch("/api/minds", { headers: { "x-evolutio-keeper": sessionStorage.getItem("evo_keeper_token") } }).then(r => r.json())`,
    );
    const found = (list.minds || []).find((m) => m.name === "Preset Arg Check");
    return found && JSON.stringify(found.args) === JSON.stringify(["--tools", "", "--strict-mcp-config"]) ? found : null;
  });
  console.log("PASS B10 keeper form preserves exact empty-string '' argument");

  await keeper.eval(`(async () => {
    const r = await fetch("/api/minds/add", {
      method: "POST",
      headers: { "content-type": "application/json", "x-evolutio-keeper": sessionStorage.getItem("evo_keeper_token") },
      body: JSON.stringify({
        name: "E2E Scripted Mind",
        kind: "command",
        command: "python3",
        args: [${JSON.stringify(MIND_SCRIPT)}],
        select: true
      })
    });
    if (!r.ok) throw new Error("add mind failed: " + r.status);
  })()`);

  const play = await openTab(playUrl);
  await waitFor("play /frame/ loaded", async () => (await play.eval("location.pathname")) === "/frame/");
  await sleep(600);

  const getStatus = () => play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  const getLives = () => play.eval(`fetch("/api/lives", { credentials: "same-origin" }).then(r => r.json())`);
  const getGameVersion = () =>
    play.eval(`(() => {
      const f = document.getElementById("game-frame");
      return f && f.contentDocument ? f.contentDocument.documentElement.dataset.evoVersion || "" : "";
    })()`);
  const getGameCarry = () =>
    play.eval(`(() => {
      const f = document.getElementById("game-frame");
      return f && f.contentDocument ? f.contentDocument.documentElement.dataset.evoCarry || "" : "";
    })()`);

  async function sendWish(text, litter = 1) {
    // Wait until frame UI has settled (either resting coil, open input, or dismissible status).
    await waitFor(
      "frame coil ready",
      () =>
        play.eval(`Boolean(
          document.getElementById("action-dismiss") ||
          document.getElementById("coil-open-btn") ||
          document.getElementById("wish-input")
        )`),
      10000,
      100,
    );
    await play.eval(`(() => {
      const dismiss = document.getElementById("action-dismiss");
      if (dismiss) dismiss.click();
    })()`);
    await sleep(80);
    await play.eval(`(() => {
      const openBtn = document.getElementById("coil-open-btn");
      if (openBtn) openBtn.click();
    })()`);
    await waitFor(
      litter === 3 ? "wish-input and action-litter present" : "wish-input present",
      () =>
        play.eval(
          litter === 3
            ? `Boolean(document.getElementById("wish-input") && document.getElementById("action-litter"))`
            : `Boolean(document.getElementById("wish-input"))`,
        ),
      10000,
      100,
    );
    await play.eval(`(() => {
      const input = document.getElementById("wish-input");
      input.value = ${JSON.stringify(text)};
      input.dispatchEvent(new Event("input", { bubbles: true }));
      if (${litter} === 3) {
        document.getElementById("action-litter").click();
      } else {
        document.getElementById("coil-form").requestSubmit();
      }
    })()`);
  }

  const life0 = (await getStatus()).life;

  // Scenario 1: Good wish born
  await sendWish("good-wish: glow mint", 1);
  const life1 = await waitFor("Scenario 1 born", async () => {
    const st = await getStatus();
    return st.life !== life0 ? st.life : null;
  }, 20000);
  await waitFor("Scenario 1 good-1", async () => (await getGameVersion()) === "good-1", 10000);
  console.log("PASS 1/6 good wish born:", life1);

  // Scenario 2: Trial repair + world save carry-over
  await sendWish("repair-wish: broken then fixed", 1);
  const life2 = await waitFor("Scenario 2 repaired born", async () => {
    const st = await getStatus();
    return st.life !== life1 ? st.life : null;
  }, 25000);
  await waitFor(
    "Scenario 2 repaired-2 + carried save",
    async () => (await getGameVersion()) === "repaired-2" && (await getGameCarry()) === "WORLD-CARRIED-FROM-good-1",
    10000,
  );
  console.log("PASS 2/6 bad wish repaired & old world save reached new version:", life2);

  // B2: Missing ES module import fails trial; player sees plain sentence while mind & diagnostic log receive the exact file name
  const livesBeforeB2 = (await getLives()).length;
  await sendWish("blank-missing-import", 1);
  const b2Stillborn = await waitFor("B2 missing import stillborn", async () => {
    const lives = await getLives();
    return lives.slice(livesBeforeB2).find((l) => l.fate === "stillborn") || null;
  }, 25000);
  if (!b2Stillborn.note.includes("could not run cleanly") || b2Stillborn.note.includes("does-not-exist-module.js")) {
    throw new Error(`Expected plain player sentence on stillborn note (no raw file name), got: ${b2Stillborn.note}`);
  }
  const mindFeedback = fs.existsSync(MIND_FEEDBACK_LOG) ? fs.readFileSync(MIND_FEEDBACK_LOG, "utf8") : "";
  if (!mindFeedback.includes("does-not-exist-module.js")) {
    throw new Error("Mind did not receive technical missing-module reason for repair");
  }
  const stillbornLogPath = path.join(DATA_DIR, "log", "stillborn.log");
  const stillbornLog = fs.existsSync(stillbornLogPath) ? fs.readFileSync(stillbornLogPath, "utf8") : "";
  if (!stillbornLog.includes("does-not-exist-module.js") && !serverLogs.join("").includes("does-not-exist-module.js")) {
    throw new Error("Technical failure reason was not recorded in logs");
  }
  await waitFor("B2 wish cleared", async () => (await getStatus()).wish === null, 10000);
  console.log("PASS B2 missing ES module import failed trial (plain note for player, technical reason to mind & logs)");

  // B2b: Missing <script src> fails trial
  const livesBeforeMs = (await getLives()).length;
  await sendWish("blank-missing-script", 1);
  await waitFor("B2b missing script stillborn", async () => {
    const lives = await getLives();
    return lives.slice(livesBeforeMs).some((l) => l.fate === "stillborn");
  }, 25000);
  await waitFor("B2b wish cleared", async () => (await getStatus()).wish === null, 10000);
  console.log("PASS B2b missing <script src> failed trial");

  // Scenario 3: Hopeless wish leaves previous life untouched
  const livesBeforeH = (await getLives()).length;
  await sendWish("hopeless-wish: always broken", 1);
  await waitFor("Scenario 3 stillborn", async () => {
    const lives = await getLives();
    return lives.slice(livesBeforeH).some((l) => l.fate === "stillborn");
  }, 25000);
  await waitFor("Scenario 3 wish cleared", async () => (await getStatus()).wish === null, 10000);
  if ((await getStatus()).life !== life2 || (await getGameVersion()) !== "repaired-2") {
    throw new Error("Scenario 3 previous life was disturbed");
  }
  console.log("PASS 3/6 hopeless wish failed with previous life untouched:", life2);

  // Scenario 4 (B5a): Broken frame automatic rollback without manual Page.reload
  await sendWish("broken-frame-wish", 1);
  await waitFor("Scenario 4 broken frame born", async () => (await getStatus()).life !== life2, 25000);
  await waitFor(
    "Scenario 4 broken frame loaded",
    async () => (await play.eval(`document.body && document.body.dataset.brokenFrame === "1"`)) === true,
    10000,
  );
  await waitFor(
    "Scenario 4 automatic rollback without manual reload",
    async () => {
      const st = await getStatus();
      const stillBroken = await play.eval(`Boolean(document.body && document.body.dataset.brokenFrame === "1")`);
      return st.life === life2 && !stillBroken && (await getGameVersion()) === "repaired-2";
    },
    20000,
    400,
  );
  console.log("PASS 4/6 broken frame rolled back & recovered automatically:", life2);

  // Scenario 5: Litter of 3 chosen via new Litter UI
  await sendWish("litter-wish: three variants", 3);
  await waitFor(
    "Scenario 5 litter 3 dishes",
    async () => (await play.eval(`document.querySelectorAll("#litter-overlay.open .litter-dish [data-choose-id]").length`)) === 3,
    35000,
  );
  await play.eval(`document.querySelectorAll("#litter-overlay.open .litter-dish [data-choose-id]")[1].click()`);
  const lifeChosen = await waitFor("Scenario 5 chosen litter born", async () => {
    const st = await getStatus();
    return st.life !== life2 ? st.life : null;
  }, 15000);
  await waitFor("Scenario 5 litter-2 live", async () => (await getGameVersion()) === "litter-2", 10000);
  const siblings = (await getLives()).filter((l) => l.fate === "sibling");
  if (siblings.length !== 2) throw new Error(`Expected 2 siblings, got ${siblings.length}`);
  console.log("PASS 5/6 litter of three with choice made:", lifeChosen);

  // Scenario 6: Return via Keeper /recovery and branch
  await keeper.send("Page.navigate", { url: `${keeperOrigin}/recovery` });
  await waitFor("keeper /recovery", async () => (await keeper.eval("location.pathname")) === "/recovery");
  const retRes = await keeper.eval(`(async () => {
    const r = await fetch("/api/recovery/return", {
      method: "POST",
      headers: { "content-type": "application/json", "x-evolutio-keeper": sessionStorage.getItem("evo_keeper_token") },
      body: JSON.stringify({ life: ${JSON.stringify(life1)} })
    });
    return await r.json();
  })()`);
  if (!retRes.ok) throw new Error("Return failed: " + JSON.stringify(retRes));
  await waitFor(
    "Scenario 6 returned to life1",
    async () => (await getStatus()).life === life1 && (await getGameVersion()) === "good-1",
    10000,
  );

  await sendWish("branch-wish: new branch", 1);
  const lifeBranch = await waitFor("Scenario 6 branch wish born", async () => {
    const st = await getStatus();
    return st.life !== life1 ? st.life : null;
  }, 20000);
  await waitFor("Scenario 6 branch-after-return live", async () => (await getGameVersion()) === "branch-after-return", 10000);
  const branchObj = (await getLives()).find((l) => l.id === lifeBranch);
  if (!branchObj || branchObj.parent !== life1) throw new Error("Wrong branch parent");
  console.log("PASS 6/6 returned and branched:", life1, "->", lifeBranch);

  // B18: Cookie flood on play origin leaves Keeper unaffected
  await play.eval(`(() => {
    const pad = "x".repeat(350);
    for (let i = 0; i < 150; i++) document.cookie = "flood" + i + "=" + pad + "; path=/";
  })()`);
  const keeperOk = await keeper.eval(
    `fetch("/api/recovery", { headers: { "x-evolutio-keeper": sessionStorage.getItem("evo_keeper_token") } }).then(r => r.status)`,
  );
  if (keeperOk !== 200) throw new Error(`Keeper failed after cookie flood: ${keeperOk}`);
  console.log("PASS B18 keeper unaffected after 150-cookie play flood");

  keeper.close();
  play.close();
  console.log("L1_E2E_ADAPTED PASSED.");
} finally {
  await cleanup();
}
