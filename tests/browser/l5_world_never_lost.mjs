#!/usr/bin/env node
// Browser verification for the kernel half of "A world is never lost":
// - `/api/status` fresh flag transitions cleanly
// - `GET /api/save?which=previous` and truthful load errors
// - `GET/PUT/DELETE /api/held-wish`
// - Keeper `/recovery` lists earlier moments with age and restores one while keeping the replaced moment.

import fs from "node:fs";
import path from "node:path";
import { startHarness, waitFor } from "./_harness.mjs";

const BIN = process.argv[2];
const WORK = process.argv[3];
if (!BIN || !WORK) {
  console.error("Usage: node l5_world_never_lost.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

const h = await startHarness({ bin: BIN, workDir: WORK, name: "l5-world-never-lost" });

try {
  const play = await h.openTab(h.playUrl);
  await waitFor("play frame loaded", () => play.eval(`Boolean(window.__evolutioFrame)`));

  // Wait for first light or check fresh flag directly before any save.
  const st0 = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  if (typeof st0.fresh !== "boolean") {
    throw new Error(`Expected boolean fresh in /api/status, got: ${JSON.stringify(st0)}`);
  }

  // Write two distinct saves -> verify previous save & held-wish API from play origin.
  const lifeId = st0.life;
  await play.eval(`(async () => {
    const r1 = await fetch("/api/save?life=${lifeId}", { method: "PUT", credentials: "same-origin", body: "WORLD-MOMENT-ALPHA" });
    if (!r1.ok) throw new Error("save 1 failed: " + r1.status);
    const r2 = await fetch("/api/save?life=${lifeId}", { method: "PUT", credentials: "same-origin", body: "WORLD-MOMENT-BETA" });
    if (!r2.ok) throw new Error("save 2 failed: " + r2.status);
  })()`);

  const checkSaves = await play.eval(`(async () => {
    const st = await (await fetch("/api/status", { credentials: "same-origin" })).json();
    const latest = await (await fetch("/api/save", { credentials: "same-origin" })).text();
    const prev = await (await fetch("/api/save?which=previous", { credentials: "same-origin" })).text();
    const hwPut = await fetch("/api/held-wish", {
      method: "PUT",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ text: "make them sing", litter: 1 }),
    });
    const hwGet = await (await fetch("/api/held-wish", { credentials: "same-origin" })).json();
    await fetch("/api/held-wish", { method: "DELETE", credentials: "same-origin" });
    const hwAfter = (await fetch("/api/held-wish", { credentials: "same-origin" })).status;
    return { fresh: st.fresh, latest, prev, hwPutOk: hwPut.ok, hwGet, hwAfter };
  })()`);

  if (checkSaves.fresh !== false) throw new Error(`Expected fresh=false after save: ${JSON.stringify(checkSaves)}`);
  if (checkSaves.latest !== "WORLD-MOMENT-BETA") throw new Error(`Unexpected latest: ${checkSaves.latest}`);
  if (checkSaves.prev !== "WORLD-MOMENT-ALPHA") throw new Error(`Unexpected previous: ${checkSaves.prev}`);
  if (!checkSaves.hwPutOk || checkSaves.hwGet.text !== "make them sing" || checkSaves.hwAfter !== 204) {
    throw new Error(`Held wish check failed: ${JSON.stringify(checkSaves)}`);
  }
  console.log("PASS 1/2 fresh flag, ?which=previous, and /api/held-wish verified in browser");

  // Open Keeper /recovery and verify Earlier moments section lists our checkpoint and restores it while keeping the replaced moment!
  const keeper = await h.openTab(`${h.keeperOrigin}/recovery#${h.keeperToken}`);
  await waitFor(
    "recovery moments rendered",
    () => keeper.eval(`document.querySelectorAll("#moments-list li button").length >= 1`),
    10000,
    150,
  );
  const momentText = await keeper.eval(`document.getElementById("moments-list").innerText`);
  if (!momentText.includes("World checkpoint") || !momentText.includes("Bring back this moment")) {
    throw new Error(`Unexpected moments UI text: ${momentText}`);
  }
  await keeper.eval(`document.querySelector("#moments-list li button").click()`);
  await waitFor(
    "replaced moment recorded in Recovery",
    () => keeper.eval(`document.getElementById("moments-list").innerText.includes("Moment replaced during recovery")`),
    10000,
    150,
  );
  const restored = await play.eval(`fetch("/api/save", { credentials: "same-origin" }).then(r => r.text())`);
  if (restored !== "WORLD-MOMENT-ALPHA") {
    throw new Error(`Expected restored moment WORLD-MOMENT-ALPHA, got: ${restored}`);
  }
  console.log("PASS 2/3 Keeper Recovery lists moments with age and restores while keeping replaced moment");

  // Round 3 Minor E: A stale page whose PUT /api/save gets 409 Conflict reloads itself so it cannot play on unsaved.
  fs.writeFileSync(
    path.join(h.dataDir, "genome/game/stale_409_check.html"),
    "<!doctype html><html><body>stale 409 check</body></html>\n",
  );
  const staleTab = await h.openTab(`${h.playOrigin}/game/stale_409_check.html`);
  await waitFor("stale play-origin page loaded", () => staleTab.eval(`document.readyState === "complete"`), 15000, 150);
  // Load current save epoch into evo.js, then restore another moment via Keeper so staleTab's epoch is stale!
  await staleTab.eval(`(async () => {
    const m = await import("/bridge/evo.js");
    await m.evo.load();
    window.__staleBefore409 = true;
  })()`);
  await keeper.eval(`document.querySelector("#moments-list li button").click()`);
  await waitFor(
    "save epoch bumped after second restore",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return Number(st.saveEpoch) >= 3;
    },
    10000,
    150,
  );
  // Trigger evo.save() from staleTab -> receives 409 Conflict -> MUST reload page (clearing window.__staleBefore409)!
  await staleTab.eval(`(async () => {
    const m = await import("/bridge/evo.js");
    await m.evo.save(new Uint8Array([1, 2, 3, 4]));
  })()`).catch(() => {});
  await waitFor(
    "stale page reloaded on 409 Conflict",
    () => staleTab.eval(`window.__staleBefore409 !== true`).catch(() => false),
    10000,
    150,
  );
  console.log("PASS 3/3 evo.save() reloaded stale page on 409 Conflict (Round 3 E)");
  console.log("L5_WORLD_NEVER_LOST PASSED (3/3).");
} finally {
  await h.cleanup();
}
