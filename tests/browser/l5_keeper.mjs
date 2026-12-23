// L5 browser suite: Minds page UX, forbidden-words audit on the main path,
// keychain-note placement, save -> automatic self-test -> held wish flow,
// Recovery portraits + plain-words version authors, and 1100x800 + 420x800 screenshots.
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { CdpClient, sleep, waitFor } from "./_harness.mjs";

const BIN = process.argv[2] ? path.resolve(process.argv[2]) : "";
const EVIDENCE_DIR = process.argv[3] ? path.resolve(process.argv[3]) : "";
if (!BIN || !EVIDENCE_DIR) {
  console.error("Usage: node l5_keeper.mjs <evolutio-bin> <evidence-dir>");
  process.exit(2);
}

const FORBIDDEN_MAIN_PATH_RE = /\b(command|preset|environment|endpoint|base\s+url|mcp|cli|token)\b/i;

const SHOTS_DIR = path.join(EVIDENCE_DIR, "keeper-shots");
const DATA_DIR = path.join(EVIDENCE_DIR, "L5-keeper-data");
const CHROME_PROFILE = path.join(EVIDENCE_DIR, "L5-keeper-chrome");
const FAKE_MIND_PY = path.join(EVIDENCE_DIR, "L5-keeper-mind.py");

fs.rmSync(DATA_DIR, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
fs.rmSync(CHROME_PROFILE, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
fs.mkdirSync(SHOTS_DIR, { recursive: true });
fs.mkdirSync(DATA_DIR, { recursive: true });
fs.mkdirSync(CHROME_PROFILE, { recursive: true });

fs.writeFileSync(
  FAKE_MIND_PY,
  `import sys
prompt = sys.stdin.read()
if "Say hello." in prompt:
    print("Hello from your connected mind!")
else:
    print('<say>Adding a soft mint shimmer.</say>')
    print('<write path="game/shimmer.txt">\\nshimmer\\n</write>')
    print('<done title="Soft shimmer">The water carries a gentle shimmer.</done>')
`,
);

// Local fake OpenAI-compatible server for testing expert/HTTP failures and successes without calling any real AI.
const askedWith = [];
const fakeServer = http.createServer((req, res) => {
  if (req.url.startsWith("/needs-key/")) {
    let body = "";
    req.on("data", (d) => (body += d));
    req.on("end", () => {
      const key = (req.headers.authorization || "").replace("Bearer ", "");
      askedWith.push(`${body ? JSON.parse(body).model : "models"} ${key}`);
      res.writeHead(401, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: { message: "Incorrect API key provided" } }));
    });
    return;
  }
  if (req.url === "/badkey/models" || req.url === "/badkey/chat/completions") {
    res.writeHead(401, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: { message: "Incorrect API key provided" } }));
    return;
  }
  if (req.url === "/good/models") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ data: [{ id: "fake-model-1" }] }));
    return;
  }
  if (req.url === "/good/chat/completions") {
    res.writeHead(200, { "content-type": "text/event-stream" });
    res.end(
      'data: {"choices":[{"delta":{"content":"Hello! Ready to evolve."},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n',
    );
    return;
  }
  res.writeHead(404);
  res.end();
});

await new Promise((resolve) => fakeServer.listen(0, "127.0.0.1", resolve));
const fakePort = fakeServer.address().port;

const serverProc = spawn(BIN, ["serve", "--data", DATA_DIR], {
  env: { ...process.env, EVOLUTIO_NO_KEYCHAIN: "1", RUST_LOG: "info" },
  stdio: ["ignore", "pipe", "pipe"],
});

let chromeProc = null;

async function cleanup() {
  try {
    fakeServer.close();
  } catch {}
  if (chromeProc && !chromeProc.killed) chromeProc.kill("SIGTERM");
  if (serverProc && !serverProc.killed) serverProc.kill("SIGTERM");
  await sleep(150);
  fs.rmSync(CHROME_PROFILE, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.rmSync(DATA_DIR, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.rmSync(FAKE_MIND_PY, { force: true });
}

async function assertCleanMainPath(cdp, stepName) {
  const text = await cdp.eval(`document.body.innerText`);
  const m = text.match(FORBIDDEN_MAIN_PATH_RE);
  if (m) {
    throw new Error(`Forbidden word "${m[0]}" found on main path at step "${stepName}":\n${text}`);
  }
}

async function snapBoth(cdp, slug) {
  await cdp.setViewport(1100, 800);
  await sleep(120);
  await cdp.screenshot(path.join(SHOTS_DIR, `${slug}-1100x800.png`));

  await cdp.setViewport(420, 800);
  await sleep(120);
  const overflow = await cdp.eval(
    `document.documentElement.scrollWidth - document.documentElement.clientWidth`,
  );
  if (overflow > 2) {
    throw new Error(`Horizontal overflow (${overflow}px) at 420x800 on step ${slug}`);
  }
  await cdp.screenshot(path.join(SHOTS_DIR, `${slug}-420x800.png`));

  await cdp.setViewport(1100, 800);
  await sleep(60);
}

try {
  let playUrl = "";
  let keeperUrl = "";
  serverProc.stdout.on("data", (d) => {
    for (const line of d.toString().split("\n")) {
      if (line.startsWith("Play:")) playUrl = line.replace("Play:", "").trim();
      if (line.startsWith("Keeper:")) keeperUrl = line.replace("Keeper:", "").trim();
    }
  });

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
      "--window-size=1100,800",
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

  // 1. Open Play tab and hold a wish with NO mind connected yet.
  const play = await openTab(playUrl);
  await waitFor("play /frame/ loaded", async () => (await play.eval("location.pathname")) === "/frame/");
  await sleep(700);

  // Trigger first wish on the blank coil -> held in no-mind state!
  await waitFor("blank wish-input", () => play.eval(`Boolean(document.getElementById("wish-input"))`));
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "Make the water shimmer softly";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor(
    "held wish in no-mind state",
    () => play.eval(`document.getElementById("coil-root")?.dataset.state === "no-mind"`),
    10000,
  );
  console.log("PASS held wish queued in no-mind state");

  // 2. Open Keeper Minds page.
  const keeper = await openTab(keeperUrl);
  await waitFor(
    "keeper /minds ready",
    () => keeper.eval(`document.querySelector("h1")?.textContent === "Which AI do you use?"`),
    10000,
  );
  await sleep(350);

  // Verify keychain note is NOT shown on the choose screen.
  const keychainVisibleOnChoose = await keeper.eval(`(() => {
    const el = document.getElementById("keychain-inline-note");
    return Boolean(el && el.offsetParent !== null);
  })()`);
  if (keychainVisibleOnChoose) {
    throw new Error("Keychain note must NOT be visible before a key field is shown");
  }
  await assertCleanMainPath(keeper, "choose");
  await snapBoth(keeper, "01-choose");
  console.log("PASS 01-choose (clean main path, no keychain note)");

  // 3. Anthropic step -> verify keychain note IS beside key field, then trigger failure feedback!
  await keeper.eval(`document.querySelector('[data-choice-id="anthropic"]').click()`);
  await waitFor(
    "anthropic step visible",
    () => keeper.eval(`!document.getElementById("minds-step-setup").classList.contains("hidden")`),
  );
  const keychainVisibleOnKey = await keeper.eval(`(() => {
    const el = document.getElementById("keychain-inline-note");
    return Boolean(el && el.offsetParent !== null && el.textContent.toLowerCase().includes("keychain"));
  })()`);
  if (!keychainVisibleOnKey) {
    throw new Error("Keychain note MUST be visible beside the key field on key-based services");
  }
  await assertCleanMainPath(keeper, "anthropic-step");
  await snapBoth(keeper, "02-anthropic-step");

  // Trigger validation failure on missing key (shows clear next step).
  await keeper.eval(`document.getElementById("setup-form").requestSubmit()`);
  await waitFor(
    "anthropic failure box visible",
    () => keeper.eval(`!document.getElementById("setup-feedback").classList.contains("hidden")`),
  );
  await assertCleanMainPath(keeper, "anthropic-fail");
  await snapBoth(keeper, "03-anthropic-fail");
  console.log("PASS 02/03 Anthropic step + keychain note beside key + failure guidance");

  // 4. Back -> Google Gemini step.
  await keeper.eval(`document.getElementById("setup-back-btn").click()`);
  await keeper.eval(`document.querySelector('[data-choice-id="gemini"]').click()`);
  await waitFor(
    "gemini heading",
    () => keeper.eval(`document.getElementById("setup-heading").textContent.includes("Google Gemini")`),
  );
  await assertCleanMainPath(keeper, "gemini-step");
  await snapBoth(keeper, "04-gemini-step");

  // 5. Back -> OpenAI step.
  await keeper.eval(`document.getElementById("setup-back-btn").click()`);
  await keeper.eval(`document.querySelector('[data-choice-id="openai"]').click()`);
  await waitFor(
    "openai heading",
    () => keeper.eval(`document.getElementById("setup-heading").textContent.includes("OpenAI")`),
  );
  await assertCleanMainPath(keeper, "openai-step");
  await snapBoth(keeper, "05-openai-step");

  // 6. Back -> Local AI step: verify NO keychain note shown, then trigger local-not-running failure!
  await keeper.eval(`document.getElementById("setup-back-btn").click()`);
  await keeper.eval(`document.querySelector('[data-choice-id="local"]').click()`);
  await waitFor(
    "local heading",
    () => keeper.eval(`document.getElementById("setup-heading").textContent.includes("Local AI")`),
  );
  const keychainVisibleOnLocal = await keeper.eval(`(() => {
    const el = document.getElementById("keychain-inline-note");
    return Boolean(el && el.offsetParent !== null);
  })()`);
  if (keychainVisibleOnLocal) {
    throw new Error("Keychain note MUST NOT appear on Local AI setup where no key is needed");
  }
  await assertCleanMainPath(keeper, "local-step");
  await snapBoth(keeper, "06-local-step");

  await keeper.eval(`document.getElementById("check-local-btn").click()`);
  await waitFor(
    "local check failure or result",
    () =>
      keeper.eval(
        `!document.getElementById("setup-feedback").classList.contains("hidden") || document.getElementById("status-line").textContent.includes("Found")`,
      ),
    10000,
  );
  await assertCleanMainPath(keeper, "local-fail");
  await snapBoth(keeper, "07-local-fail");
  console.log("PASS 04/05/06/07 Gemini, OpenAI, Local AI (no keychain note) + failure check");

  // 7. Back -> Found on this computer (Claude) if detected on PATH: verify no keychain note, clean words!
  await keeper.eval(`document.getElementById("setup-back-btn").click()`);
  const hasFoundClaude = await keeper.eval(`Boolean(document.querySelector('[data-choice-id="found-claude"]'))`);
  if (hasFoundClaude) {
    await keeper.eval(`document.querySelector('[data-choice-id="found-claude"]').click()`);
    await sleep(120);
    await assertCleanMainPath(keeper, "installed-claude");
    const kc = await keeper.eval(`Boolean(document.getElementById("keychain-inline-note")?.offsetParent)`);
    if (kc) throw new Error("Keychain note must not appear for installed Claude app");
    await snapBoth(keeper, "08-installed-step");
    await keeper.eval(`document.getElementById("setup-back-btn").click()`);
    console.log("PASS 08 installed Claude step (clean words, no keychain note)");
  }

  // 8. Expert "Other (advanced)" path: test HTTP failure (bad key) -> then real connect + auto-test -> held wish fires!
  await keeper.eval(`document.getElementById("open-other-btn").click()`);
  await waitFor(
    "other step visible",
    () => keeper.eval(`!document.getElementById("minds-step-other").classList.contains("hidden")`),
  );
  await keeper.eval(`(() => {
    document.getElementById("mind-name").value = "Local Test HTTP";
    document.getElementById("mind-url").value = "http://127.0.0.1:${fakePort}/badkey";
    document.getElementById("mind-key").value = "FAKE_WRONG_KEY";
    document.getElementById("mind-model").value = "fake-model-1";
    document.getElementById("add-mind-form").requestSubmit();
  })()`);
  await waitFor(
    "bad key failure shown with next step",
    () =>
      keeper.eval(
        `document.getElementById("other-feedback").classList.contains("error") && document.getElementById("other-feedback").textContent.toLowerCase().includes("key")`,
      ),
    10000,
  );
  await snapBoth(keeper, "09-other-fail");
  console.log("PASS 09 Other advanced failure shows actionable next step");

  // Correct the key and the address in the form, then "Test again": it must test what the form says now.
  await keeper.eval(`(() => {
    document.getElementById("mind-url").value = "http://127.0.0.1:${fakePort}/needs-key";
    document.getElementById("other-load-models-btn").click();
  })()`);
  await waitFor("Load models still has the typed key", () => askedWith.at(-1) === "models FAKE_WRONG_KEY", 5000);
  await keeper.eval(`(() => {
    document.getElementById("mind-key").value = "FAKE_RIGHT_KEY";
    document.getElementById("mind-model").value = "fake-model-2";
    document.getElementById("other-retest-btn").click();
  })()`);
  await waitFor("Test again uses the corrected details", () => askedWith.at(-1) === "fake-model-2 FAKE_RIGHT_KEY", 5000);
  await waitFor("failure shown again", () =>
    keeper.eval(`document.getElementById("other-feedback").classList.contains("error") && !document.getElementById("other-retest-btn").disabled`), 5000);
  console.log("PASS Test again and Load models use what the form says now");

  const keyAfterSwitch = await keeper.eval(`(() => {
    document.querySelector('[data-kind-choice="anthropic"]').click();
    return document.getElementById("mind-key").value;
  })()`);
  if (keyAfterSwitch) throw new Error("a key typed for one service stayed in the form for another");
  console.log("PASS another kind of service starts with an empty key");

  // The same on the guided path most players take.
  await keeper.eval(`document.getElementById("other-back-btn").click()`);
  await keeper.eval(`document.querySelector('[data-choice-id="local"]').click()`);
  await keeper.eval(`(() => {
    document.getElementById("setup-model").value = "no-such-model";
    document.getElementById("setup-form").requestSubmit();
  })()`);
  await waitFor("local failure", () =>
    keeper.eval(`!document.getElementById("setup-retest-btn").classList.contains("hidden") && !document.getElementById("setup-retest-btn").disabled`), 10000);
  await keeper.eval(`(() => {
    document.getElementById("setup-model").value = "corrected-model";
    document.getElementById("setup-retest-btn").click();
  })()`);
  await waitFor("guided Test again saves the corrected model", async () => {
    const minds = JSON.parse(fs.readFileSync(path.join(DATA_DIR, "minds.json"), "utf8")).minds;
    return minds.some((m) => m.model === "corrected-model");
  }, 10000);
  await waitFor("guided test over", () => keeper.eval(`!document.getElementById("setup-retest-btn").disabled`), 10000);
  await keeper.eval(`document.getElementById("setup-back-btn").click()`);
  await keeper.eval(`document.getElementById("open-other-btn").click()`);
  console.log("PASS guided Test again uses the corrected model");

  // Back (removes failed draft) -> connect working scripted mind via Other -> auto-test succeeds -> held wish fires on play tab!
  await keeper.eval(`document.getElementById("other-back-btn").click()`);
  await keeper.eval(`document.getElementById("open-other-btn").click()`);
  await keeper.eval(`(() => {
    document.querySelector('[data-kind-choice="command"]').click();
    document.getElementById("mind-name").value = "L5 Test Mind";
    document.getElementById("mind-command").value = "python3";
    document.getElementById("mind-args").value = ${JSON.stringify(FAKE_MIND_PY)};
    document.getElementById("add-mind-form").requestSubmit();
  })()`);
  await waitFor(
    "auto-test succeeded and connected",
    () =>
      keeper.eval(
        `!document.getElementById("other-feedback").classList.contains("error") && document.getElementById("other-feedback").textContent.includes("is connected")`,
      ),
    10000,
  );
  await snapBoth(keeper, "10-connected-success");
  console.log("PASS 10 Save -> automatic self-test -> connected");

  // Bring the Play tab back to the front (mimicking switching back / returning to the game)
  // so the held wish runs its visible trial and births automatically!
  await play.send("Page.bringToFront");
  const bornLife = await waitFor(
    "held wish automatically sent and born",
    async () => {
      const lives = await play.eval(
        `fetch("/api/lives", { credentials: "same-origin" }).then(r => r.json())`,
      );
      return lives.find((l) => l.title === "Soft shimmer") || null;
    },
    25000,
    300,
  );
  console.log("PASS held wish automatically ran and birthed:", bornLife.id);

  // 9. Navigate to Recovery: verify round portraits AND plain author names (no "by first"!).
  await keeper.send("Page.bringToFront");
  await keeper.send("Page.navigate", { url: `${keeperOrigin}/recovery` });
  await waitFor(
    "recovery loaded with versions",
    () => keeper.eval(`document.querySelectorAll("#lives-list li.row").length >= 2`),
    10000,
  );
  await waitFor(
    "recovery portrait img rendered",
    () =>
      keeper.eval(`(() => {
        const imgs = Array.from(document.querySelectorAll("img.life-portrait"));
        return imgs.some(i => i.complete && i.naturalWidth > 0);
      })()`),
    10000,
  );
  const recText = await keeper.eval(`document.body.innerText`);
  if (recText.includes("by first")) {
    throw new Error(`Recovery still shows raw "by first":\n${recText}`);
  }
  if (!recText.includes("Starting cell")) {
    throw new Error(`Recovery missing plain "Starting cell":\n${recText}`);
  }
  if (!recText.includes("Shaped by L5 Test Mind")) {
    throw new Error(`Recovery missing plain "Shaped by L5 Test Mind":\n${recText}`);
  }
  await snapBoth(keeper, "11-recovery-portraits");
  console.log("PASS 11 Recovery shows real round portraits and plain-words authors");

  keeper.close();
  play.close();
  console.log("L5_KEEPER PASSED.");
} finally {
  await cleanup();
}
