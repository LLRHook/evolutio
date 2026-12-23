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
  { name: "l1_e2e", file: path.join(here, "l1_e2e.mjs") },
];

const t0 = Date.now();

function runSuite(suite) {
  return new Promise((resolve) => {
    const start = Date.now();
    const subDir = path.join(WORK, `L4-run-${suite.name}`);
    fs.mkdirSync(subDir, { recursive: true });
    const proc = spawn(process.execPath, [suite.file, BIN, subDir], {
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

const results = await Promise.all(suites.map(runSuite));
const totalMs = Date.now() - t0;

let passed = 0;
let failed = 0;
for (const r of results) {
  const status = r.code === 0 ? "PASS" : "FAIL";
  if (r.code === 0) passed++;
  else failed++;
  console.log(`\n=== ${status} ${r.name} (${(r.ms / 1000).toFixed(1)}s) ===`);
  if (r.out.trim()) console.log(r.out.trim());
  if (r.err.trim()) console.error(r.err.trim());
}

console.log(`\nSUMMARY: ${passed} passed, ${failed} failed in ${(totalMs / 1000).toFixed(1)}s`);
process.exit(failed === 0 ? 0 : 1);
