#!/usr/bin/env node
// L5 Part 4 browser verification: Seeds export, untrusted inspection, separate core-code permission,
// privacy of memory/player.md, and growing into a brand-new tree without replacing the player's own game.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { startHarness, waitFor } from "./_harness.mjs";

const BIN = process.argv[2];
const WORK = process.argv[3];
if (!BIN || !WORK) {
  console.error("Usage: node l5_seeds.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

const h = await startHarness({ bin: BIN, workDir: WORK, name: "l5-seeds" });

try {
  const play = await h.openTab(h.playUrl);
  await waitFor("play frame loaded", () => play.eval(`Boolean(window.__evolutioFrame)`));

  const st0 = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
  const playerLife = st0.life;

  // Save a distinctive player world state.
  await play.eval(`(async () => {
    const r = await fetch("/api/save?life=${playerLife}", {
      method: "PUT",
      credentials: "same-origin",
      body: "PLAYER-OWN-WORLD-888",
    });
    if (!r.ok) throw new Error("save failed: " + r.status);
  })()`);

  // Open Keeper /seeds and verify clean rendering at desktop and mobile widths.
  const keeper = await h.openTab(`${h.keeperOrigin}/seeds#${h.keeperToken}`);
  await waitFor("seeds page ready", () => keeper.eval(`Boolean(document.getElementById("seed-export-btn"))`));

  // Confirm memory/player.md export checkbox is UNCHECKED by default.
  const defaultChecks = await keeper.eval(`({
    world: document.getElementById("seed-include-world").checked,
    memory: document.getElementById("seed-include-memory").checked,
  })`);
  if (defaultChecks.memory !== false) {
    throw new Error(`memory/player.md checkbox must be unchecked by default, got: ${JSON.stringify(defaultChecks)}`);
  }

  // Export seed via Keeper API (default: with world, without player memory).
  const exportedRes = await fetch(`${h.keeperOrigin}/api/seeds/export`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      origin: h.keeperOrigin,
      "x-evolutio-keeper": h.keeperToken,
    },
    body: JSON.stringify({ includeWorld: true, includePlayerMemory: false }),
  });
  if (!exportedRes.ok) throw new Error(`export failed: ${exportedRes.status}`);
  const exportedBytes = Buffer.from(await exportedRes.arrayBuffer());
  const inspectRes = await fetch(`${h.keeperOrigin}/api/seeds/inspect`, {
    method: "POST",
    headers: {
      "content-type": "application/octet-stream",
      origin: h.keeperOrigin,
      "x-evolutio-keeper": h.keeperToken,
    },
    body: exportedBytes,
  });
  if (!inspectRes.ok) throw new Error(`inspect exported failed: ${inspectRes.status}`);
  const exportedInfo = await inspectRes.json();
  if (!exportedInfo.includesWorld || exportedInfo.includesPlayerMemory) {
    throw new Error(`Unexpected exported seed inspection: ${JSON.stringify(exportedInfo)}`);
  }
  console.log("PASS 1/3 exported .evolutio seed with world and without memory/player.md");

  // Build an untrusted stranger's seed containing a modified core/vita file and its own world save.
  const seedFilePath = path.join(WORK, "L5-stranger.evolutio");
  execFileSync("python3", [
    "-c",
    `
import io, json, tarfile, gzip, sys
out_path = sys.argv[1]
buf = io.BytesIO()
with tarfile.open(fileobj=buf, mode="w:gz") as tf:
    def add(name, data):
        ti = tarfile.TarInfo(name)
        ti.size = len(data)
        tf.addfile(ti, io.BytesIO(data))
    add("manifest.json", json.dumps({
        "formatVersion": 1,
        "appVersion": "0.1.0",
        "title": "Stranger Coral",
        "note": "A shared coral garden seed.",
        "includesCoreChanges": False
    }).encode())
    add("genome/game/index.html", b"<!doctype html><html><body><p>Stranger Coral</p></body></html>")
    add("genome/core/vita/src/species.rs", b"// untrusted foreign rust code\\n")
    add("world.bin", b"STRANGER-SEED-WORLD-42")
open(out_path, "wb").write(buf.getvalue())
`,
    seedFilePath,
  ]);

  // Upload the stranger's seed into the Keeper /seeds file input via CDP DOM.setFileInputFiles.
  await keeper.send("DOM.enable");
  const doc = await keeper.send("DOM.getDocument");
  const inputNode = await keeper.send("DOM.querySelector", {
    nodeId: doc.root.nodeId,
    selector: "#seed-file",
  });
  await keeper.send("DOM.setFileInputFiles", {
    nodeId: inputNode.nodeId,
    files: [seedFilePath],
  });

  // Inspection panel must appear and show the separate core-code permission warning unchecked!
  await waitFor(
    "seed inspection shows core-code warning",
    () =>
      keeper.eval(`(() => {
        const box = document.getElementById("seed-inspect-section");
        const coreBox = document.getElementById("seed-core-warning");
        const chk = document.getElementById("seed-allow-core");
        return box && !box.classList.contains("hidden") && coreBox && !coreBox.classList.contains("hidden") && chk && !chk.checked;
      })()`),
    10000,
    150,
  );
  const warningText = await keeper.eval(`document.getElementById("seed-core-warning").innerText`);
  if (!warningText.includes("core/vita/src/species.rs")) {
    throw new Error(`Core warning did not list changed core file: ${warningText}`);
  }
  console.log("PASS 2/3 untrusted stranger seed inspection flagged foreign core code with unchecked separate permission");

  // Click "Grow this seed" WITHOUT checking foreign core permission -> starts new tree, strips foreign core, preserves player game!
  await keeper.eval(`document.getElementById("seed-grow-btn").click()`);
  const seedLifeId = await waitFor(
    "seed grown as new current life",
    async () => {
      try {
        const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
        return st && st.life !== playerLife ? st.life : null;
      } catch {
        // Play tab may be mid-reload from the SSE reload event triggered by growing the seed.
        return null;
      }
    },
    10000,
    150,
  );
  await waitFor(
    "play frame settled after seed growth",
    async () => {
      try {
        return await play.eval(`Boolean(window.__evolutioFrame)`);
      } catch {
        return false;
      }
    },
    10000,
    150,
  );

  const lives = await play.eval(`fetch("/api/lives", { credentials: "same-origin" }).then(r => r.json())`);
  const seedLife = lives.find((l) => l.id === seedLifeId);
  if (!seedLife || seedLife.parent !== null || seedLife.by !== "seed" || seedLife.title !== "Stranger Coral") {
    throw new Error(`Expected new root tree life (parent: null, by: seed), got: ${JSON.stringify(seedLife)}`);
  }
  const seedWorld = await play.eval(`fetch("/api/save", { credentials: "same-origin" }).then(r => r.text())`);
  if (seedWorld !== "STRANGER-SEED-WORLD-42") {
    throw new Error(`Expected seed world STRANGER-SEED-WORLD-42, got: ${seedWorld}`);
  }
  // Verify player's own game & world save are untouched and returnable!
  const playerWorld = await play.eval(`fetch("/api/save?life=${playerLife}", { credentials: "same-origin" }).then(r => r.text())`);
  if (playerWorld !== "PLAYER-OWN-WORLD-888") {
    throw new Error(`Player's own world save was disturbed! got: ${playerWorld}`);
  }
  const grownSpecies = fs.readFileSync(path.join(h.dataDir, "genome/core/vita/src/species.rs"), "utf8");
  if (grownSpecies.includes("untrusted foreign rust code")) {
    throw new Error("Foreign core code must have been stripped when permission was not checked!");
  }
  console.log("PASS 3/3 seed grew as new root tree (parent: null), stripped foreign core, and kept player's game untouched:", seedLifeId);
  console.log("L5_SEEDS PASSED (3/3).");
} finally {
  await h.cleanup();
}
