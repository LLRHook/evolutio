// L5 end-to-end core rebuild suite:
// 1. Scripted mind edits core/vita (with intentional compiler error on round 1 -> recovered on round 2),
//    gets permission via Keeper /core, builds engine/vita.wasm WITHOUT restarting, and the running game shows the change.
// 2. Scripted mind edits core/kernel/src/play_server/api.rs, gets permission via Keeper /core,
//    rebuilds the kernel + passes --self-test, restarts via the self-launcher, and /api/status shows the change.
// 3. Rebuilt kernel that crashes at start is automatically replaced by the previous working core.
// 4. Rebuilt kernel that starts but hangs is automatically killed and replaced by the previous working core.
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { CdpClient, sleep, waitFor } from "./_harness.mjs";

const BIN = process.argv[2] ? path.resolve(process.argv[2]) : "";
const EVIDENCE_DIR = process.argv[3] ? path.resolve(process.argv[3]) : "";
const SHARED_TARGET = process.argv[4] ? path.resolve(process.argv[4]) : "";
if (!BIN || !EVIDENCE_DIR) {
  console.error("Usage: node l5_core_rebuild.mjs <evolutio-bin> <evidence-dir> [cargo-target-dir]");
  process.exit(2);
}

const WORK = path.join(EVIDENCE_DIR, "L5-core-rebuild");
const DATA_DIR = path.join(WORK, "data");
const CHROME_PROFILE = path.join(WORK, "chrome");
const MIND_PY = path.join(WORK, "mind.py");
const CARGO_TARGET = SHARED_TARGET || path.join(WORK, "target");

fs.rmSync(DATA_DIR, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
fs.rmSync(CHROME_PROFILE, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
fs.mkdirSync(DATA_DIR, { recursive: true });
fs.mkdirSync(CHROME_PROFILE, { recursive: true });

fs.writeFileSync(
  MIND_PY,
  `import sys
prompt = sys.stdin.read()

if "Say hello." in prompt:
    print("Hello from core rebuild mind.")
elif "rebuild-engine-vita" in prompt:
    if "<build ok>" in prompt:
        print('<say>The new simulation engine is ready.</say>')
        print('<write path="game/rules/engine_check.js">')
        print('export default { name: "engine_check", every: 1, apply(world) { const sp = world.species(); if (sp && sp.length) document.documentElement.dataset.evoSpecies0 = sp[0].name; } };')
        print('</write>')
        print('<done title="Aura species">Species names now end with aura from the rebuilt Rust engine.</done>')
    elif "<build error>" in prompt:
        # Round 2: received trimmed compiler error -> fix core/vita/src/species.rs and build cleanly!
        print('<say>Fixing the compiler error in the simulation engine.</say>')
        print('<change path="core/vita/src/species.rs">')
        print('<old>')
        print('                name: BOGUS_SYNTAX_ERROR,')
        print('</old>')
        print('<new>')
        print('                name: format!("{}-aura", s.name),')
        print('</new>')
        print('</change>')
        print('<build/>')
    else:
        # Round 1: introduce a compiler error first to prove compiler errors reach the mind cleanly.
        print('<say>Editing the Rust simulation engine.</say>')
        print('<change path="core/vita/src/species.rs">')
        print('<old>')
        print('                name: s.name.clone(),')
        print('</old>')
        print('<new>')
        print('                name: BOGUS_SYNTAX_ERROR,')
        print('</new>')
        print('</change>')
        print('<build/>')
elif "rebuild-second-kernel-b" in prompt:
    if "<build ok>" in prompt:
        print('<done title="Kernel Core B">Switched status endpoint to Core B.</done>')
    else:
        print('<say>Updating the Rust core to version B.</say>')
        print('<change path="core/kernel/src/play_server/api.rs">')
        print('<old>')
        print('        "coreBuildTag": "rebuilt-by-mind",')
        print('</old>')
        print('<new>')
        print('        "coreBuildTag": "rebuilt-by-mind-B",')
        print('</new>')
        print('</change>')
        print('<build/>')
elif "rebuild-kernel-status" in prompt:
    if "<build ok>" in prompt:
        print('<say>Switching to the rebuilt core now.</say>')
        print('<done title="Custom core">Added a custom core marker visible in status.</done>')
    else:
        print('<say>Updating the Rust core status endpoint.</say>')
        print('<change path="core/kernel/src/play_server/api.rs">')
        print('<old>')
        print('        "mode": state.mode,')
        print('    }))')
        print('</old>')
        print('<new>')
        print('        "mode": state.mode,')
        print('        "coreBuildTag": "rebuilt-by-mind",')
        print('    }))')
        print('</new>')
        print('</change>')
        print('<build/>')
`,
);

function startEvolutio(extraEnv = {}) {
  const proc = spawn(BIN, ["serve", "--data", DATA_DIR], {
    env: {
      ...process.env,
      EVOLUTIO_NO_KEYCHAIN: "1",
      EVOLUTIO_CORE_TARGET_DIR: CARGO_TARGET,
      EVOLUTIO_REBUILD_PROFILE: "debug",
      EVOLUTIO_CORE_ALIVE_TIMEOUT_SECS: "3",
      RUST_LOG: "info",
      ...extraEnv,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let playUrls = [];
  let keeperUrls = [];
  let logs = "";
  proc.stdout.on("data", (d) => {
    const s = d.toString();
    logs += s;
    for (const line of s.split("\n")) {
      if (line.startsWith("Play:")) playUrls.push(line.replace("Play:", "").trim());
      if (line.startsWith("Keeper:")) keeperUrls.push(line.replace("Keeper:", "").trim());
    }
  });
  proc.stderr.on("data", (d) => {
    logs += d.toString();
  });
  return {
    proc,
    playUrls,
    keeperUrls,
    logs: () => logs,
  };
}

let chromeProc = null;
let srv = null;

async function cleanup() {
  if (chromeProc && !chromeProc.killed) chromeProc.kill("SIGTERM");
  if (srv && srv.proc && !srv.proc.killed) srv.proc.kill("SIGTERM");
  await sleep(200);
  fs.rmSync(CHROME_PROFILE, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.rmSync(DATA_DIR, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.rmSync(MIND_PY, { force: true });
}

try {
  // Start evolutio through its own self-launcher (EVOLUTIO_CORE_CHILD NOT set!).
  srv = startEvolutio();
  await waitFor("initial serve URLs", () => srv.playUrls.length >= 1 && srv.keeperUrls.length >= 1, 20000, 100);
  let playUrl = srv.playUrls[0];
  let keeperUrl = srv.keeperUrls[0];
  let keeperOrigin = new URL(keeperUrl).origin;
  let keeperToken = new URL(keeperUrl).hash.slice(1);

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
      "--window-size=960,640",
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
    cdp.targetId = target.id;
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    return cdp;
  }

  async function closeTab(cdp) {
    if (!cdp) return;
    try {
      cdp.close();
    } catch {}
    if (cdp.targetId) {
      await fetch(`http://127.0.0.1:${cdpPort}/json/close/${cdp.targetId}`).catch(() => {});
    }
    await sleep(150);
  }

  // Register scripted mind via Keeper API.
  const addRes = await fetch(`${keeperOrigin}/api/minds/add`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      origin: keeperOrigin,
      "x-evolutio-keeper": keeperToken,
    },
    body: JSON.stringify({
      name: "Core Mind",
      kind: "command",
      command: "python3",
      args: [MIND_PY],
      select: true,
    }),
  });
  if (!addRes.ok) throw new Error(`add mind failed: ${addRes.status}`);

  const play = await openTab(playUrl);
  await waitFor("play frame loaded", async () => (await play.eval("location.pathname")) === "/frame/");
  await sleep(600);

  // Helper: auto-approve pending core rebuild requests via Keeper /api/core/decide.
  let approvedBuilds = 0;
  async function approveNextCoreBuild(expectedKind) {
    const pending = await waitFor(
      `pending ${expectedKind} core build`,
      async () => {
        const res = await fetch(`${keeperOrigin}/api/core`, {
          headers: { "x-evolutio-keeper": keeperToken },
        });
        const data = await res.json();
        return data.pendingBuild || null;
      },
      180000,
      200,
    );
    if (pending.kind !== expectedKind) {
      throw new Error(`Expected pending build kind ${expectedKind}, got ${pending.kind}`);
    }
    const dec = await fetch(`${keeperOrigin}/api/core/decide`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        origin: keeperOrigin,
        "x-evolutio-keeper": keeperToken,
      },
      body: JSON.stringify({ id: pending.id, allow: true }),
    });
    if (!dec.ok) throw new Error(`decide failed: ${dec.status}`);
    approvedBuilds++;
    return pending;
  }

  // === 1. Engine-only rebuild (core/vita) with compiler error recovery & NO restart ===
  const life0 = (await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`)).life;
  // Wait for frame status/mind hydration and submit via the coil so first-light division begins.
  await waitFor(
    "blank wish-input and connected mind",
    () =>
      play.eval(`Boolean(
        document.getElementById("wish-input") &&
        window.__evolutioFrame &&
        window.__evolutioFrame.coilState
      )`),
    15000,
    150,
  );
  await sleep(250);
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "rebuild-engine-vita";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);
  await waitFor(
    "engine rebuild wish accepted",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return Boolean(st.wish) || st.life !== life0;
    },
    15000,
    200,
  );

  // Approve round 1 (intentionally has compiler error -> sent back to mind -> fixed in round 2).
  await approveNextCoreBuild("engine");
  // Approve round 2 (fixed Rust code -> builds vita.wasm only, NO restart!).
  await approveNextCoreBuild("engine");

  const lifeAfterEngine = await waitFor(
    "engine-only wish born without restart",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return st.life !== life0 ? st.life : null;
    },
    360000,
    400,
  );
  if (srv.playUrls.length !== 1) {
    throw new Error(`Engine-only rebuild must NOT restart kernel (saw ${srv.playUrls.length} launches)`);
  }
  const speciesName = await waitFor(
    "running game displays rebuilt vita.wasm species ending in '-aura'",
    async () => {
      const name = await play.eval(`(() => {
        const f = document.getElementById("game-frame");
        if (!f || !f.contentWindow) return "";
        const viaRule = f.contentDocument?.documentElement?.dataset?.evoSpecies0 || "";
        if (viaRule.endsWith("-aura")) return viaRule;
        const g = f.contentWindow.__evolutioGame;
        const sp = g && g.world ? g.world.species() : [];
        return (sp && sp[0] && sp[0].name) || "";
      })()`);
      return name && name.endsWith("-aura") ? name : null;
    },
    15000,
    250,
  );
  console.log("PASS 1/4 engine-only core/vita rebuild (no restart, compiler error recovered), species:", speciesName, "life:", lifeAfterEngine);

  // === 2. Kernel rebuild (core/kernel) -> --self-test -> launcher restarts -> /api/status shows new field ===
  await play.eval(`fetch("/api/wish", {
    method: "POST",
    credentials: "same-origin",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ text: "rebuild-kernel-status", litter: 1 })
  })`);

  await approveNextCoreBuild("kernel");

  // Wait for launcher to spawn the rebuilt kernel (2nd Play/Keeper URL printed!).
  await waitFor("rebuilt kernel relaunched by self-launcher", () => srv.playUrls.length >= 2 && srv.keeperUrls.length >= 2, 360000, 400);
  playUrl = srv.playUrls[1];
  keeperUrl = srv.keeperUrls[1];
  keeperOrigin = new URL(keeperUrl).origin;
  keeperToken = new URL(keeperUrl).hash.slice(1);

  // Close the previous play tab before opening the relaunched core's tab so the Web Lock is released.
  await closeTab(play);
  const play2 = await openTab(playUrl);
  await waitFor("rebuilt play frame loaded", async () => (await play2.eval("location.pathname")) === "/frame/");
  await waitFor("Core A frame ready and active", () => play2.eval(`Boolean(window.__evolutioFrame && window.__evolutioFrame.windowActive)`));
  await sleep(400);
  const rebuiltStatus = await play2.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  if (rebuiltStatus.coreBuildTag !== "rebuilt-by-mind") {
    throw new Error(`Expected coreBuildTag="rebuilt-by-mind" in /api/status, got: ${JSON.stringify(rebuiltStatus)}`);
  }
  const lifeCoreA = rebuiltStatus.life;
  const activeCoreA = (
    await (await fetch(`${keeperOrigin}/api/core`, { headers: { "x-evolutio-keeper": keeperToken } })).json()
  ).activeCore;
  if (!activeCoreA) {
    throw new Error("Expected activeCore to be set after kernel rebuild A");
  }
  console.log("PASS 2a/5 kernel rebuild Core A switched on restart, activeCore:", activeCoreA, "status.coreBuildTag:", rebuiltStatus.coreBuildTag);

  // === 2b. Build Core B, then return to Core A and prove running core switches back to Core A ===
  await play2.eval(`fetch("/api/wish", {
    method: "POST",
    credentials: "same-origin",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ text: "rebuild-second-kernel-b", litter: 1 })
  })`);
  await approveNextCoreBuild("kernel");

  await waitFor("Core B relaunched by self-launcher", () => srv.playUrls.length >= 3 && srv.keeperUrls.length >= 3, 360000, 400);
  playUrl = srv.playUrls[2];
  keeperUrl = srv.keeperUrls[2];
  keeperOrigin = new URL(keeperUrl).origin;
  keeperToken = new URL(keeperUrl).hash.slice(1);

  await closeTab(play2);
  const play2b = await openTab(playUrl);
  await waitFor("Core B frame loaded", async () => (await play2b.eval("location.pathname")) === "/frame/");
  await waitFor("Core B frame active", () => play2b.eval(`Boolean(window.__evolutioFrame && window.__evolutioFrame.windowActive)`));
  const statusB = await play2b.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  if (statusB.coreBuildTag !== "rebuilt-by-mind-B") {
    throw new Error(`Expected coreBuildTag="rebuilt-by-mind-B" in Core B, got: ${JSON.stringify(statusB)}`);
  }
  console.log("PASS 2b/5 kernel rebuild Core B running, status.coreBuildTag:", statusB.coreBuildTag);

  // Return to lifeCoreA -> launcher must switch back from Core B to Core A!
  await play2b.eval(`fetch("/api/return", {
    method: "POST",
    credentials: "same-origin",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ life: ${JSON.stringify(lifeCoreA)} })
  })`);
  await waitFor("Core A relaunched on return from Core B", () => srv.playUrls.length >= 4 && srv.keeperUrls.length >= 4, 30000, 200);
  playUrl = srv.playUrls[3];
  keeperUrl = srv.keeperUrls[3];
  keeperOrigin = new URL(keeperUrl).origin;
  keeperToken = new URL(keeperUrl).hash.slice(1);

  await closeTab(play2b);
  const play2aBack = await openTab(playUrl);
  await waitFor("Core A returned frame loaded", async () => (await play2aBack.eval("location.pathname")) === "/frame/");
  const statusBackA = await play2aBack.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  if (statusBackA.coreBuildTag !== "rebuilt-by-mind" || statusBackA.life !== lifeCoreA) {
    throw new Error(`Returning to Core A did not restore Core A! got: ${JSON.stringify(statusBackA)}`);
  }
  const activeCoreId = activeCoreA;
  console.log("PASS 2c/5 returned from Core B to Core A and running core is Core A:", statusBackA.coreBuildTag);

  await closeTab(play2aBack);
  srv.proc.kill("SIGTERM");
  await new Promise((r) => srv.proc.once("exit", r));
  await sleep(600);

  // === 3. Kernel that crashes at start is replaced by the previous working core (rebuilt-by-mind!) ===
  const crashDir = path.join(DATA_DIR, "cores", "core-bad-crash");
  fs.mkdirSync(crashDir, { recursive: true });
  const crashBin = path.join(crashDir, "evolutio");
  fs.writeFileSync(crashBin, "#!/bin/sh\necho intentional-crash >&2\nexit 1\n", { mode: 0o755 });
  fs.writeFileSync(
    path.join(DATA_DIR, "cores", "state.json"),
    JSON.stringify({ active: "core-bad-crash", previous: activeCoreId, failures: 0, unproven: true }),
  );
  fs.writeFileSync(path.join(DATA_DIR, "cores", "current"), "core-bad-crash");

  srv = startEvolutio();
  await waitFor("fallback after crash", () => srv.playUrls.length >= 1 && srv.keeperUrls.length >= 1, 20000, 100);
  const crashPlayUrl = srv.playUrls[0];
  const crashKeeperUrl = srv.keeperUrls[0];
  const crashKeeperOrigin = new URL(crashKeeperUrl).origin;
  const crashKeeperToken = new URL(crashKeeperUrl).hash.slice(1);

  // Round 3 D4: Polling /api/status before the frame renders must NOT clear coreFallbackNotice!
  const playAuthRes = await fetch(crashPlayUrl, { redirect: "manual" });
  const playCookie = (playAuthRes.headers.get("set-cookie") || "").split(";")[0];
  const [cookieName, ...cookieValParts] = playCookie.split("=");
  const cookieValue = cookieValParts.join("=");
  const playOrigin = new URL(crashPlayUrl).origin;
  const stBefore1 = await (await fetch(`${playOrigin}/api/status`, { headers: { cookie: playCookie } })).json();
  const stBefore2 = await (await fetch(`${playOrigin}/api/status`, { headers: { cookie: playCookie } })).json();
  if (!stBefore1.coreFallbackNotice || !stBefore2.coreFallbackNotice) {
    throw new Error(`D4 FAILED: /api/status cleared fallback notice before frame displayed it! s1=${JSON.stringify(stBefore1.coreFallbackNotice)} s2=${JSON.stringify(stBefore2.coreFallbackNotice)}`);
  }

  // Hand the already-exchanged play cookie to Chromium via CDP (the URL token is single-use) and open /frame/.
  const play3 = await openTab("about:blank");
  await play3.send("Network.enable");
  await play3.send("Network.setCookie", {
    name: cookieName,
    value: cookieValue,
    url: `${playOrigin}/`,
    httpOnly: true,
    sameSite: "Strict",
  });
  await play3.send("Page.navigate", { url: `${playOrigin}/frame/` });
  await waitFor("play3 loaded", async () => (await play3.eval("location.pathname")) === "/frame/");
  const stAfterCrash = await play3.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  if (stAfterCrash.coreBuildTag !== "rebuilt-by-mind") {
    throw new Error(`Crash fallback did not restore previous core! got: ${JSON.stringify(stAfterCrash)}`);
  }

  // Round 3 D4: Frame displays the one-time notice mentioning Keeper -> Core, then acknowledges it on disk.
  const noticeText = await waitFor(
    "frame displays one-time core fallback notice",
    () =>
      play3.eval(`(() => {
        const el = document.getElementById("core-fallback-note");
        if (!el || el.classList.contains("hidden")) return "";
        return (el.innerText || "").trim();
      })()`),
    15000,
    150,
  );
  if (!noticeText.toLowerCase().includes("switched back") || !noticeText.includes("Core")) {
    throw new Error(`D4 FAILED: unexpected fallback notice text: ${JSON.stringify(noticeText)}`);
  }
  await waitFor(
    "coreFallbackNotice cleared after frame displayed it",
    async () => {
      const st = await play3.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      const diskState = JSON.parse(fs.readFileSync(path.join(DATA_DIR, "cores", "state.json"), "utf8"));
      return !st.coreFallbackNotice && !diskState.fallback_notice;
    },
    10000,
    150,
  );
  // Reload frame -> one-time notice must NOT reappear.
  await play3.send("Page.reload");
  await waitFor("play3 reloaded", async () => (await play3.eval("location.pathname")) === "/frame/");
  await sleep(600);
  const hiddenAfterReload = await play3.eval(`(() => {
    const el = document.getElementById("core-fallback-note");
    return !el || el.classList.contains("hidden");
  })()`);
  if (!hiddenAfterReload) {
    throw new Error("D4 FAILED: fallback notice reappeared after reload");
  }

  // Round 3 A (easy undo): Keeper /core exposes revertedCore and one-click restore button.
  const keeperCoreInfo = await (
    await fetch(`${crashKeeperOrigin}/api/core`, { headers: { "x-evolutio-keeper": crashKeeperToken } })
  ).json();
  if (keeperCoreInfo.revertedCore !== "core-bad-crash") {
    throw new Error(`Expected revertedCore="core-bad-crash" in Keeper /api/core, got: ${JSON.stringify(keeperCoreInfo)}`);
  }
  const keeperCoreTab = await openTab(`${crashKeeperOrigin}/core#${crashKeeperToken}`);
  const restoreBtnText = await waitFor(
    "Keeper /core shows one-click restore reverted core button",
    () =>
      keeperCoreTab.eval(`(() => {
        const b = document.getElementById("core-restore-reverted-btn");
        return b && !b.classList.contains("hidden") ? (b.innerText || "").trim() : "";
      })()`),
    10000,
    150,
  );
  if (!restoreBtnText.includes("core-bad-crash")) {
    throw new Error(`Expected restore button to name core-bad-crash, got: ${JSON.stringify(restoreBtnText)}`);
  }
  await closeTab(keeperCoreTab);

  console.log("PASS 3/5 crashing kernel replaced automatically by previous working core + D4 one-time frame notice + Keeper restore button:", activeCoreId);
  await closeTab(play3);
  srv.proc.kill("SIGTERM");
  await new Promise((r) => srv.proc.once("exit", r));
  await sleep(600);

  // === 4. Kernel that starts but hangs is killed after alive timeout and replaced by previous core ===
  const hangDir = path.join(DATA_DIR, "cores", "core-bad-hang");
  fs.mkdirSync(hangDir, { recursive: true });
  const hangBin = path.join(hangDir, "evolutio");
  fs.writeFileSync(hangBin, "#!/bin/sh\nexec sleep 60\n", { mode: 0o755 });
  fs.writeFileSync(
    path.join(DATA_DIR, "cores", "state.json"),
    JSON.stringify({ active: "core-bad-hang", previous: activeCoreId, failures: 0, unproven: true }),
  );
  fs.writeFileSync(path.join(DATA_DIR, "cores", "current"), "core-bad-hang");

  srv = startEvolutio();
  await waitFor("fallback after hang", () => srv.playUrls.length >= 1, 20000, 100);
  const play4 = await openTab(srv.playUrls[0]);
  await waitFor("play4 loaded", async () => (await play4.eval("location.pathname")) === "/frame/");
  const stAfterHang = await play4.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  if (stAfterHang.coreBuildTag !== "rebuilt-by-mind") {
    throw new Error(`Hang fallback did not restore previous core! got: ${JSON.stringify(stAfterHang)}`);
  }
  console.log("PASS 4/4 hanging kernel killed after alive timeout and replaced by previous core:", activeCoreId);
  await closeTab(play4);

  console.log("L5_CORE_REBUILD PASSED (5/5).");
} finally {
  await cleanup();
}
