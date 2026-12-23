// Browser acceptance suite 3: replacing the whole game with a small card game and returning,
// choosing a litter (including reload recovery before choosing), and the lineage with 200 versions.
import fs from "node:fs";
import path from "node:path";
import { sleep, startHarness, waitFor } from "./_harness.mjs";

const BIN = path.resolve(process.argv[2] || "");
const WORK = path.resolve(process.argv[3] || "");
if (!BIN || !WORK) {
  console.error("Usage: node suite_lineage_litter.mjs <evolutio-bin> <work-dir>");
  process.exit(2);
}

const mindScript = path.join(WORK, "L4-lineage-mind.py");
fs.mkdirSync(WORK, { recursive: true });
fs.writeFileSync(
  mindScript,
  `import sys, re
prompt = sys.stdin.read()

if "card-game-wish" in prompt:
    print('<say>Turning the dish into a quiet card table.</say>')
    print('<write path="game/index.html">')
    print('''<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Evolutio Cards</title>
<style>html,body{margin:0;width:100%;height:100%;background:#1E4D2B;color:#FFB3C7;font-family:sans-serif;display:flex;align-items:center;justify-content:center;overflow:hidden}
#table{display:flex;gap:18px;align-items:center}
.card{width:110px;height:156px;border-radius:16px;border:2px solid #FFB3C7;background:#12301B;color:#FFB3C7;font-size:24px;cursor:pointer}
canvas{position:fixed;inset:0;width:100%;height:100%;pointer-events:none;z-index:0}
#table{position:relative;z-index:1}
</style></head><body><canvas id="field"></canvas><div id="table"></div><script type="module" src="./main.js"></script></body></html>''')
    print('</write>')
    print('<write path="game/main.js">')
    print('''import { evo } from "/bridge/evo.js";
document.documentElement.dataset.genre = "card-game";
evo.filter({ field: "#1E4D2B", specimen: "#FFB3C7" });
const table = document.getElementById("table");
const suits = ["Leaf", "Eye", "Shell", "Tail"];
let score = 0;
for (const s of suits) {
  const b = document.createElement("button");
  b.className = "card";
  b.textContent = s;
  b.addEventListener("click", () => { score += 1; b.textContent = s + " (" + score + ")"; });
  table.appendChild(b);
}
const c = document.getElementById("field");
const ctx = c.getContext("2d");
function draw() {
  c.width = Math.max(1, window.innerWidth);
  c.height = Math.max(1, window.innerHeight);
  ctx.fillStyle = "#1E4D2B";
  ctx.fillRect(0, 0, c.width, c.height);
  ctx.fillStyle = "#FFB3C7";
  ctx.beginPath();
  ctx.arc(c.width * 0.5, c.height * 0.25, 22, 0, Math.PI * 2);
  ctx.fill();
  requestAnimationFrame(draw);
}
requestAnimationFrame(draw);
''')
    print('</write>')
    print('<done title="Card game">Replaced the living dish with a four-card game.</done>')
elif "litter-three-wish" in prompt:
    m = re.search(r"variant (\\d+) of 3", prompt)
    idx = m.group(1) if m else "1"
    filters = {"1": ("abyss", "#0B3F5E", "#115075", "#06263A", "#FFC48A"),
               "2": ("moss", "#1E4D2B", "#276137", "#12301B", "#FFB3C7"),
               "3": ("indigo", "#3A2A6B", "#493685", "#241945", "#F3E48B")}
    name, field, center, edge, spec = filters.get(idx, filters["1"])
    print(f'<say>Growing {name} variant {idx}.</say>')
    print('<change path="game/laws.json">')
    print('<old>')
    print('  "filter": {')
    print('    "name": "wine",')
    print('    "field": "#5B1033",')
    print('    "fieldCenter": "#6E1640",')
    print('    "fieldEdge": "#3C0820",')
    print('    "specimen": "#B9F3DA"')
    print('  },')
    print('</old>')
    print('<new>')
    print('  "filter": {')
    print(f'    "name": "{name}",')
    print(f'    "field": "{field}",')
    print(f'    "fieldCenter": "{center}",')
    print(f'    "fieldEdge": "{edge}",')
    print(f'    "specimen": "{spec}"')
    print('  },')
    print('</new>')
    print('</change>')
    print(f'<done title="{name.title()} light">Shifted the microscope filter to {name}.</done>')
else:
    print('<say>Quiet change.</say>')
    print('<done title="Quiet">Kept everything steady.</done>')
`,
);

const h = await startHarness({ bin: BIN, workDir: WORK, name: "lineage" });
try {
  await h.addCommandMind({
    name: "Lineage Mind",
    command: "python3",
    args: [mindScript],
    select: true,
  });

  const play = await h.openTab(h.playUrl);
  await play.setViewport(960, 600);
  await waitFor("frame loaded", async () => (await play.eval("location.pathname")) === "/frame/");
  await waitFor(
    "game booted",
    async () => await play.eval(`Boolean(document.getElementById("game-frame")?.contentWindow?.__evolutioGame)`),
  );

  // Trigger first light so we start from a lit living world.
  await play.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 480, y: 280, button: "left", clickCount: 1 });
  await play.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: 480, y: 280, button: "left", clickCount: 1 });
  await waitFor("resting coil", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "resting", 15000);
  const lifeFirst = await play.eval(`window.__evolutioFrame.currentLife`);

  // 1. Litter of three: recover after reload, then choose variant 2!
  await play.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "open");
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "litter-three-wish";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("action-litter").click();
  })()`);

  await waitFor(
    "litter overlay opened with 3 live dishes",
    async () => (await play.eval(`document.querySelectorAll("#litter-overlay.open .litter-dish iframe").length`)) === 3,
    40000,
  );
  // Reload while litter is waiting -> must recover all 3 dishes cleanly!
  await play.send("Page.reload", {});
  await waitFor(
    "litter recovered after page reload",
    async () => (await play.eval(`document.querySelectorAll("#litter-overlay.open .litter-dish button[data-choose-id]").length`)) === 3,
    15000,
  );
  await play.eval(`document.querySelectorAll("#litter-overlay.open .litter-dish button[data-choose-id]")[1].click()`);
  const lifeMoss = await waitFor(
    "chosen litter born",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return st.life !== lifeFirst && st.wish === null ? st.life : null;
    },
    15000,
  );
  await waitFor(
    "litter overlay closed and moss game loaded",
    async () =>
      await play.eval(`(() => {
        const closed = document.getElementById("litter-overlay").hidden === true;
        const field = getComputedStyle(document.documentElement).getPropertyValue("--field").trim().toLowerCase();
        return closed && field === "#1e4d2b";
      })()`),
    10000,
  );
  console.log("PASS 1/3 litter of 3 recovered after reload and chosen:", lifeMoss);

  // 2. Replace the whole game with a small card game, play a card, then return via Lineage!
  await play.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for card game", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "open");
  await play.eval(`(() => {
    const input = document.getElementById("wish-input");
    input.value = "card-game-wish";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("coil-form").requestSubmit();
  })()`);

  const lifeCards = await waitFor(
    "card game born",
    async () => {
      const st = await play.eval(`fetch("/api/status", { credentials: "same-origin" }).then(r => r.json())`);
      return st.life !== lifeMoss && st.wish === null ? st.life : null;
    },
    25000,
  );
  await waitFor(
    "card game iframe active and playable",
    async () =>
      await play.eval(`(() => {
        const doc = document.getElementById("game-frame")?.contentDocument;
        return doc && doc.documentElement.dataset.genre === "card-game" && doc.querySelectorAll(".card").length === 4;
      })()`),
    10000,
  );
  await play.eval(`document.getElementById("game-frame").contentDocument.querySelector(".card").click()`);
  const cardLabel = await play.eval(`document.getElementById("game-frame").contentDocument.querySelector(".card").textContent`);
  if (!cardLabel.includes("(1)")) throw new Error(`Card click did not work: ${cardLabel}`);

  // Open Lineage from the coil and return to lifeMoss!
  await play.eval(`document.getElementById("coil-open-btn").click()`);
  await waitFor("coil open for lineage", async () => (await play.eval(`window.__evolutioFrame.coilState`)) === "open");
  await play.eval(`document.getElementById("action-lineage").click()`);
  await waitFor(
    "lineage overlay shows living card game + ancestors",
    async () =>
      await play.eval(`(() => {
        const el = document.getElementById("lineage-overlay");
        return !el.hidden && el.querySelectorAll(".lineage-node").length >= 4 && Boolean(el.querySelector(".lineage-node.living"));
      })()`),
  );
  await play.eval(`document.querySelector('.lineage-node[data-life-id="${lifeMoss}"]').click()`);
  await waitFor(
    "returned from card game back to living Vita world",
    async () =>
      await play.eval(`(() => {
        const g = document.getElementById("game-frame")?.contentWindow?.__evolutioGame;
        return window.__evolutioFrame?.currentLife === "${lifeMoss}" && Boolean(g) && g.creatures >= 1;
      })()`),
    15000,
  );
  console.log("PASS 2/3 replaced whole game with playable card game and returned via Lineage:", lifeCards, "->", lifeMoss);

  // 3. Lineage with 200 versions: verify clear layout, living marker, sibling endings, and no crash/hang.
  const synthResult = await play.eval(`(() => {
    const lives = [];
    const rootId = "life-root";
    lives.push({ id: rootId, parent: null, wish: "", title: "First light", note: "The first cell", by: "first", at: "2026-12-22T00:00:00Z", fate: "born" });
    const trunk = [rootId];
    let idNum = 1;
    const wishes = [
      "Give them glowing fins", "Shift to abyssal blue", "Make hunters chase light",
      "Add seasonal tides", "Let shells chime softly", "Grow drifting kelp",
      "Speed up mutation", "Make the water deeper"
    ];
    while (lives.length < 200) {
      const makeBranch = idNum % 7 === 0 && trunk.length > 2;
      const parent = makeBranch ? trunk[Math.max(0, trunk.length - 3)] : trunk[trunk.length - 1];
      const id = "life-" + String(idNum).padStart(3, "0");
      const isSib = idNum % 9 === 0;
      lives.push({
        id,
        parent,
        wish: wishes[idNum % wishes.length],
        title: "Era " + idNum,
        note: "Version " + idNum,
        by: "Mind",
        at: "2026-12-22T00:00:" + String(idNum % 60).padStart(2, "0") + "Z",
        fate: isSib ? "sibling" : "born"
      });
      if (!isSib) trunk.push(id);
      idNum++;
    }
    const livingId = trunk[trunk.length - 1];
    window.__evolutioFrame.openLineageWithLives(lives, livingId);
    const nodes = document.querySelectorAll("#lineage-overlay .lineage-node").length;
    const branches = document.querySelectorAll("#lineage-overlay .lineage-branch").length;
    const living = document.querySelector("#lineage-overlay .lineage-node.living")?.dataset.lifeId || "";
    const siblings = document.querySelectorAll("#lineage-overlay .lineage-node.sibling").length;
    return { nodes, branches, living, livingId, siblings };
  })()`);
  if (synthResult.nodes !== 200 || synthResult.branches !== 199 || synthResult.living !== synthResult.livingId || synthResult.siblings < 10) {
    throw new Error(`200-version lineage check failed: ${JSON.stringify(synthResult)}`);
  }
  console.log(`PASS 3/3 lineage with 200 versions rendered (${synthResult.nodes} nodes, ${synthResult.branches} branches, ${synthResult.siblings} siblings)`);
  console.log("SUITE_LINEAGE_LITTER PASSED (3/3).");
} finally {
  fs.rmSync(mindScript, { force: true });
  await h.cleanup();
}
