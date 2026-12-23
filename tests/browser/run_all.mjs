// Parallel runner for all Evolutio browser acceptance suites.
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const BIN = path.resolve(process.argv[2] || "");
const WORK = path.resolve(process.argv[3] || "");
if (!BIN || !WORK) {
  console.error("Usage: node run_all.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

fs.mkdirSync(WORK, { recursive: true });

const suites = [
  { name: "suite_world", file: path.join(here, "suite_world.mjs") },
  { name: "suite_wishes", file: path.join(here, "suite_wishes.mjs") },
  { name: "suite_lineage_litter", file: path.join(here, "suite_lineage_litter.mjs") },
  { name: "suite_r2_safety", file: path.join(here, "suite_r2_safety.mjs") },
  { name: "suite_r2_ux", file: path.join(here, "suite_r2_ux.mjs") },
  { name: "suite_away", file: path.join(here, "suite_away.mjs") },
  { name: "l1_e2e", file: path.join(here, "l1_e2e.mjs") },
  { name: "l5_keeper", file: path.join(here, "l5_keeper.mjs") },
  { name: "l5_trial_and_say", file: path.join(here, "l5_trial_and_say.mjs") },
  { name: "l5_world_never_lost", file: path.join(here, "l5_world_never_lost.mjs") },
  { name: "l5_seeds", file: path.join(here, "l5_seeds.mjs") },
  { name: "l5_core_rebuild", file: path.join(here, "l5_core_rebuild.mjs") },
];

const t0 = Date.now();

function runSuiteOnce(suite, attemptSuffix = "") {
  return new Promise((resolve) => {
    const start = Date.now();
    const subDir = path.join(WORK, `L5-run-${suite.name}${attemptSuffix}`);
    fs.rmSync(subDir, { recursive: true, maxRetries: 10, retryDelay: 200, force: true });
    fs.mkdirSync(subDir, { recursive: true });
    const extraArgs =
      suite.name === "l5_core_rebuild" && process.env.CARGO_TARGET_DIR
        ? [`${process.env.CARGO_TARGET_DIR}-rebuild`]
        : [];
    const proc = spawn(process.execPath, [suite.file, BIN, subDir, ...extraArgs], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    let err = "";
    proc.stdout.on("data", (d) => (out += d.toString()));
    proc.stderr.on("data", (d) => (err += d.toString()));
    proc.on("close", (code) => {
      resolve({
        name: suite.name,
        code: code ?? 1,
        ms: Date.now() - start,
        out,
        err,
      });
    });
  });
}

const REPORT_RETRY =
  process.env.BROWSER_SUITE_REPORT_RETRY === "1" ||
  process.env.BROWSER_SUITE_REPORT_RETRY === "true";

async function runSuite(suite) {
  const first = await runSuiteOnce(suite);
  if (first.code === 0 || !REPORT_RETRY) {
    return { ...first, unstable: false };
  }
  const second = await runSuiteOnce(suite, "-retry");
  return {
    ...first,
    unstable: second.code === 0,
    retryMs: second.ms,
    retryOut: second.out,
    retryErr: second.err,
  };
}

const CONCURRENCY = Math.max(1, Number(process.env.BROWSER_SUITE_CONCURRENCY || 2));
const results = new Array(suites.length);
let nextIdx = 0;
async function worker() {
  while (nextIdx < suites.length) {
    const idx = nextIdx++;
    results[idx] = await runSuite(suites[idx]);
  }
}
await Promise.all(Array.from({ length: Math.min(CONCURRENCY, suites.length) }, worker));
const totalMs = Date.now() - t0;

let passed = 0;
let failed = 0;
let unstable = 0;
for (const r of results) {
  if (r.code === 0) {
    passed++;
    console.log(`\n=== PASS ${r.name} (${(r.ms / 1000).toFixed(1)}s) ===`);
  } else if (r.unstable) {
    unstable++;
    failed++;
    console.log(
      `\n=== UNSTABLE ${r.name} (failed first run in ${(r.ms / 1000).toFixed(1)}s, passed on retry in ${(r.retryMs / 1000).toFixed(1)}s) ===`,
    );
    if (process.env.GITHUB_ACTIONS === "true") {
      console.log(`::warning::UNSTABLE browser suite ${r.name} (failed first run, passed on retry)`);
    }
  } else {
    failed++;
    console.log(`\n=== FAIL ${r.name} (${(r.ms / 1000).toFixed(1)}s) ===`);
  }
  if (r.out.trim()) console.log(r.out.trim());
  if (r.err.trim()) console.error(r.err.trim());
}

const unstableNote = unstable > 0 ? `, ${unstable} unstable` : "";
console.log(
  `\nSUMMARY: ${passed} passed, ${failed} failed${unstableNote} in ${(totalMs / 1000).toFixed(1)}s`,
);
process.exit(failed === 0 ? 0 : 1);
