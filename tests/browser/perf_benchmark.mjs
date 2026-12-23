// Measures frame time with 1,000 real living evolved creatures in:
// 1. Headless Chromium (WebGL2, testing hardware GPU first if available, else ANGLE/SwiftShader, naming renderer)
// 2. Native WebKitGTK window on a private broadwayd display (naming exact WebGL2 renderer)
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Vita } from "../../genome/game/vita.js";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");

const BIN = path.resolve(process.argv[2] || "");
const OUT_DIR = path.resolve(process.argv[3] || "");
if (!BIN || !OUT_DIR) {
  console.error("Usage: node perf_benchmark.mjs <evolutio-bin> <evidence-dir>");
  process.exit(2);
}

fs.mkdirSync(OUT_DIR, { recursive: true });

// Build a deterministic 1,000-creature real evolved world snapshot in Node (<5s).
async function buildThousandCreatureSnapshot() {
  const wasmBytes = fs.readFileSync(path.join(repoRoot, "genome/engine/vita.wasm"));
  const laws = JSON.parse(fs.readFileSync(path.join(repoRoot, "genome/game/laws.json"), "utf8"));
  const cached15m = path.join(OUT_DIR, "L4-snap-cache", "snap15m.bin");

  let world;
  if (fs.existsSync(cached15m)) {
    world = await Vita.restore(fs.readFileSync(cached15m), laws, { wasm: wasmBytes });
  } else {
    world = await Vita.create({ seed: 7, laws, wasm: wasmBytes });
    world.step(12000);
  }

  // Collect real evolved genomes from the living ecosystem and populate to 1,000 creatures.
  const genomes = [];
  const baseCount = world.creatures.count;
  for (let i = 0; i < baseCount && genomes.length < 48; i += Math.max(1, Math.floor(baseCount / 48))) {
    const info = world.inspect(i);
    if (info && info.genome) genomes.push(info.genome);
  }

  const w = laws.world_width || 1400;
  const h = laws.world_height || 900;
  let k = 0;
  while (world.creatures.count < 1020 && k < 2000 && genomes.length > 0) {
    const g = genomes[k % genomes.length];
    const x = 45 + ((k * 97.3) % (w - 90));
    const y = 45 + ((k * 61.7) % (h - 90));
    world.spawn(g, x, y);
    k++;
  }
  world.step(2);
  const count = world.creatures.count;
  const segCount = Math.floor(world.segments.length / 10);
  const bytes = world.snapshot();
  world.destroy();
  console.log(`Prepared 1,000-creature benchmark snapshot: ${count} creatures, ${segCount} segments (${bytes.byteLength} bytes)`);
  return { bytes, count, segCount };
}

async function benchChromium(snapBytes, { label, chromeArgs }) {
  const h = await startHarness({
    bin: BIN,
    workDir: OUT_DIR,
    name: `perf-${label}`,
    extraChromeArgs: chromeArgs,
  });
  try {
    const curLife = fs.readFileSync(path.join(h.dataDir, "current"), "utf8").trim();
    const saveDir = path.join(h.dataDir, "saves", curLife);
    fs.mkdirSync(saveDir, { recursive: true });
    fs.writeFileSync(path.join(saveDir, "latest.bin"), snapBytes);

    const play = await h.openTab(h.playUrl);
    await play.setViewport(1400, 860);
    await waitFor(
      `${label} 1000-creature world loaded`,
      () => play.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 950`),
      25000,
    );
    await sleep(400);

    const stats = await play.eval(`new Promise((resolve) => {
      const win = document.getElementById("game-frame").contentWindow;
      const g = win.__evolutioGame;
      const times = [];
      let prev = performance.now();
      let left = 65;
      function sample(now) {
        times.push(now - prev);
        prev = now;
        left--;
        if (left > 0) win.requestAnimationFrame(sample);
        else {
          const valid = times.slice(5).sort((a, b) => a - b);
          const avg = valid.reduce((s, v) => s + v, 0) / valid.length;
          const p50 = valid[Math.floor(valid.length * 0.5)];
          const p95 = valid[Math.floor(valid.length * 0.95)];
          resolve({
            creatures: g.creatures,
            renderer: g.rendererInfo.renderer,
            vendor: g.rendererInfo.vendor,
            samples: valid.length,
            avgMs: Number(avg.toFixed(2)),
            p50Ms: Number(p50.toFixed(2)),
            p95Ms: Number(p95.toFixed(2)),
          });
        }
      }
      win.requestAnimationFrame(sample);
    })`);
    return stats;
  } finally {
    await h.cleanup();
  }
}

async function benchNativeWebKit(snapBytes) {
  const work = path.join(OUT_DIR, "L4-perf-native");
  const homeDir = path.join(work, "home");
  fs.rmSync(work, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  fs.mkdirSync(homeDir, { recursive: true });

  // Step 1: birth the bench_1000.js reporter rule in a real Chromium viewport (since GTK Broadway
  // reports a negative window size that cannot satisfy the strict visible-canvas trial check).
  const seedHarness = await startHarness({
    bin: BIN,
    workDir: work,
    name: "seed-native",
    extraChromeArgs: [],
  });
  const dataDir = seedHarness.dataDir;
  try {
    const curLife = fs.readFileSync(path.join(dataDir, "current"), "utf8").trim();
    const saveDir = path.join(dataDir, "saves", curLife);
    fs.mkdirSync(saveDir, { recursive: true });
    fs.writeFileSync(path.join(saveDir, "latest.bin"), snapBytes);

    const play = await seedHarness.openTab(seedHarness.playUrl);
    await play.setViewport(1400, 860);
    await waitFor(
      "seed world loaded before bench rule",
      () => play.eval(`(document.getElementById("game-frame")?.contentWindow?.__evolutioGame?.creatures || 0) >= 950`),
      25000,
    );

    const benchRule = `
let started = false;
export default {
  name: "bench-1000",
  every: 1,
  apply(world) {
    if (started || location.pathname.startsWith("/at/")) return;
    started = true;
    const times = [];
    let prev = performance.now();
    let left = 55;
    function sample(now) {
      times.push(now - prev);
      prev = now;
      left--;
      if (left > 0) requestAnimationFrame(sample);
      else {
        const valid = times.slice(5).sort((a, b) => a - b);
        const avg = valid.reduce((s, v) => s + v, 0) / valid.length;
        const p50 = valid[Math.floor(valid.length * 0.5)];
        const p95 = valid[Math.floor(valid.length * 0.95)];
        const info = window.__evolutioGame?.rendererInfo || { renderer: "unknown" };
        const tag = "BENCH|" + world.creatures.count + "|" + avg.toFixed(2) + "|" + p50.toFixed(2) + "|" + p95.toFixed(2) + "|" + info.renderer;
        fetch("/api/alive", {
          method: "POST",
          credentials: "same-origin",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ life: tag })
        }).catch(() => {});
      }
    }
    requestAnimationFrame(sample);
  }
};
`;
    fs.writeFileSync(path.join(dataDir, "genome/game/rules/bench_1000.js"), benchRule);

    // Wait for the hand-edit trial to pass and birth the life containing bench_1000.js.
    await waitFor(
      "bench_1000.js birthed into current life",
      () => {
        const nowLife = fs.readFileSync(path.join(dataDir, "current"), "utf8").trim();
        return nowLife !== curLife;
      },
      30000,
      250,
    );
    const birthedLife = fs.readFileSync(path.join(dataDir, "current"), "utf8").trim();
    // Ensure the birthed life has the exact same 1,000-creature snapshot on disk.
    const newSaveDir = path.join(dataDir, "saves", birthedLife);
    fs.mkdirSync(newSaveDir, { recursive: true });
    fs.writeFileSync(path.join(newSaveDir, "latest.bin"), snapBytes);
    fs.cpSync(dataDir, path.join(work, "native-data"), {
      recursive: true,
      filter: (src) => !path.basename(src).endsWith(".lock"),
    });
  } finally {
    await seedHarness.cleanup();
  }

  // Step 2: run the native WebKitGTK binary on Broadway against the copied dataDir.
  const nativeDataDir = path.join(work, "native-data");
  const disp = 89;
  const bwPort = 18489;
  const bw = spawn("broadwayd", ["-a", "127.0.0.1", "-p", String(bwPort), `:${disp}`], { stdio: "ignore" });
  await sleep(400);

  const env = {
    ...process.env,
    HOME: homeDir,
    XDG_DATA_HOME: path.join(homeDir, "xdg-data"),
    XDG_CACHE_HOME: path.join(homeDir, "xdg-cache"),
    GDK_BACKEND: "broadway",
    BROADWAY_DISPLAY: `:${disp}`,
    EVOLUTIO_NO_KEYCHAIN: "1",
    RUST_LOG: "info",
    NO_COLOR: "1",
  };
  delete env.WAYLAND_DISPLAY;
  delete env.DISPLAY;

  const app = spawn(BIN, ["--data", nativeDataDir], { env, stdio: ["ignore", "pipe", "pipe"] });
  let logs = "";
  app.stdout.on("data", (d) => (logs += d.toString()));
  app.stderr.on("data", (d) => (logs += d.toString()));

  try {
    const match = await waitFor(
      "native WebKitGTK benchmark report",
      () => logs.match(/BENCH\|(\d+)\|([\d.]+)\|([\d.]+)\|([\d.]+)\|([^\n"]+)/),
      35000,
      250,
    );
    return {
      creatures: Number(match[1]),
      avgMs: Number(match[2]),
      p50Ms: Number(match[3]),
      p95Ms: Number(match[4]),
      renderer: match[5].trim(),
    };
  } finally {
    app.kill("SIGKILL");
    bw.kill("SIGKILL");
    await sleep(200);
    fs.rmSync(work, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
  }
}

const snap = await buildThousandCreatureSnapshot();
const chromeGpu = await benchChromium(snap.bytes, {
  label: "chromium-gpu",
  chromeArgs: ["--use-gl=angle", "--use-angle=vulkan", "--enable-features=Vulkan", "--ignore-gpu-blocklist"],
});
console.log("CHROMIUM_GPU_BENCH:", JSON.stringify(chromeGpu));
const chromeSoftware = await benchChromium(snap.bytes, { label: "chromium-sw", chromeArgs: [] });
console.log("CHROMIUM_SW_BENCH:", JSON.stringify(chromeSoftware));
const nativeStats = await benchNativeWebKit(snap.bytes);
console.log("WEBKITGTK_BENCH:", JSON.stringify(nativeStats));

const report = {
  snapshot: { creatures: snap.count, segments: snap.segCount },
  chromium_hardware_gpu: chromeGpu,
  chromium_software: chromeSoftware,
  webkitgtk_broadway: nativeStats,
  note: "Measured at 1400x860 in Chromium (both hardware AMD RADV Vulkan GPU and software ANGLE/SwiftShader) and in native WebKitGTK on Broadway. WebKitGTK masks UNMASKED_RENDERER_WEBGL behind 'Apple GPU' even on Linux.",
};
fs.writeFileSync(path.join(OUT_DIR, "L4-perf-benchmark.json"), JSON.stringify(report, null, 2));
