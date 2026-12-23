// Shared zero-dependency Node test harness for Evolutio browser tests (CDP + evolutio serve).
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Limits are written for a quiet machine. A busy or slow one gets three times as long, which
// costs nothing when things work: waiting ends as soon as the condition holds.
const PATIENCE = 3;

export async function waitFor(label, fn, limitMs = 30000, intervalMs = 200) {
  const timeoutMs = limitMs * PATIENCE;
  const start = Date.now();
  let lastErr = null;
  while (Date.now() - start < timeoutMs) {
    try {
      const val = await fn();
      if (val) return val;
    } catch (e) {
      lastErr = e;
    }
    await sleep(intervalMs);
  }
  throw new Error(
    `Timed out waiting for ${label} after ${timeoutMs}ms${lastErr ? `: ${lastErr.message}` : ""}`,
  );
}

export class CdpClient {
  constructor(wsUrl) {
    this.ws = new WebSocket(wsUrl);
    this.nextId = 1;
    this.pending = new Map();
    this.ready = new Promise((resolve, reject) => {
      this.ws.addEventListener("open", () => resolve());
      this.ws.addEventListener("error", (e) => reject(e));
    });
    this.ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
        else resolve(msg.result);
      }
    });
  }

  async send(method, params = {}) {
    await this.ready;
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async eval(expression) {
    const res = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      throw new Error(
        `JS exception: ${res.exceptionDetails.text} ${JSON.stringify(res.exceptionDetails.exception)}`,
      );
    }
    return res.result ? res.result.value : undefined;
  }

  async setViewport(width, height, deviceScaleFactor = 1) {
    await this.send("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      deviceScaleFactor,
      mobile: width <= 500,
    });
  }

  async setReducedMotion(enabled) {
    await this.send("Emulation.setEmulatedMedia", {
      features: [{ name: "prefers-reduced-motion", value: enabled ? "reduce" : "no-preference" }],
    });
  }

  async screenshot(filePath) {
    const res = await this.send("Page.captureScreenshot", { format: "png" });
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    fs.writeFileSync(filePath, Buffer.from(res.data, "base64"));
  }

  close() {
    this.ws.close();
  }
}

export async function startHarness({ bin, workDir, name, extraChromeArgs = [] }) {
  const dataDir = path.join(workDir, `L4-${name}-data`);
  const profileDir = path.join(workDir, `L4-${name}-chrome`);
  fs.rmSync(dataDir, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.rmSync(profileDir, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.mkdirSync(dataDir, { recursive: true });
  fs.mkdirSync(profileDir, { recursive: true });

  const serverProc = spawn(bin, ["serve", "--data", dataDir], {
    env: { ...process.env, EVOLUTIO_NO_KEYCHAIN: "1", RUST_LOG: "info" },
    stdio: ["ignore", "pipe", "pipe"],
  });

  const logs = [];
  let playUrl = "";
  let keeperUrl = "";
  serverProc.stdout.on("data", (d) => {
    const s = d.toString();
    logs.push(s);
    for (const line of s.split("\n")) {
      if (line.startsWith("Play:")) playUrl = line.replace("Play:", "").trim();
      if (line.startsWith("Keeper:")) keeperUrl = line.replace("Keeper:", "").trim();
    }
  });
  serverProc.stderr.on("data", (d) => logs.push(d.toString()));

  await waitFor(`${name} evolutio serve URLs`, () => playUrl && keeperUrl, 15000, 100);
  const playOrigin = new URL(playUrl).origin;
  const keeperOrigin = new URL(keeperUrl).origin;
  const keeperToken = new URL(keeperUrl).hash.slice(1);

  const chromeArgs = [
    "--headless=new",
    "--no-sandbox",
    "--disable-dev-shm-usage",
    "--enable-webgl",
    "--ignore-gpu-blocklist",
    "--use-gl=angle",
    "--use-angle=swiftshader-webgl",
    "--enable-unsafe-swiftshader",
    "--window-size=960,600",
    "--remote-debugging-port=0",
    `--user-data-dir=${profileDir}`,
    ...extraChromeArgs,
    "about:blank",
  ];

  const chromeProc = spawn("/usr/bin/chromium", chromeArgs, {
    stdio: ["ignore", "pipe", "pipe"],
  });

  let cdpPort = 0;
  chromeProc.stderr.on("data", (d) => {
    const m = d.toString().match(/DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)\//);
    if (m) cdpPort = Number(m[1]);
  });
  await waitFor(`${name} Chromium CDP port`, () => cdpPort > 0, 15000, 100);

  const openClients = [];
  async function openTab(url) {
    const res = await fetch(`http://127.0.0.1:${cdpPort}/json/new?${encodeURIComponent(url)}`, {
      method: "PUT",
    });
    const target = await res.json();
    const cdp = new CdpClient(target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    openClients.push(cdp);
    return cdp;
  }

  async function addCommandMind({ name: mindName, command, args, select = true }) {
    const res = await fetch(`${keeperOrigin}/api/minds/add`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        origin: keeperOrigin,
        "x-evolutio-keeper": keeperToken,
      },
      body: JSON.stringify({ name: mindName, kind: "command", command, args, select }),
    });
    if (!res.ok) throw new Error(`addCommandMind failed (${res.status}): ${await res.text()}`);
    return res.json();
  }

  async function setLimits(limits) {
    const res = await fetch(`${keeperOrigin}/api/limits`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        origin: keeperOrigin,
        "x-evolutio-keeper": keeperToken,
      },
      body: JSON.stringify(limits),
    });
    if (!res.ok) throw new Error(`setLimits failed (${res.status}): ${await res.text()}`);
    return res.json();
  }

  async function cleanup() {
    for (const c of openClients) {
      try { c.close(); } catch {}
    }
    if (chromeProc && !chromeProc.killed) chromeProc.kill("SIGTERM");
    if (serverProc && !serverProc.killed) serverProc.kill("SIGTERM");
    await sleep(150);
    fs.rmSync(profileDir, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
    fs.rmSync(dataDir, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  }

  return {
    dataDir,
    playUrl,
    keeperUrl,
    playOrigin,
    keeperOrigin,
    keeperToken,
    logs,
    openTab,
    addCommandMind,
    setLimits,
    cleanup,
  };
}
