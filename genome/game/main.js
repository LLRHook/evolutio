import { evo } from "/bridge/evo.js";

const canvas = document.getElementById("field");
const ctx = canvas.getContext("2d");

let laws = {
  filter: { field: "#5B1033", fieldCenter: "#6E1640", fieldEdge: "#3C0820", specimen: "#B9F3DA" },
  blank: { field: "#E6EBEA", specimen: "#17302F" },
};

let state = { divided: false, cells: [{ x: 0.5, y: 0.5, r: 22, phase: 0 }] };

async function boot() {
  try {
    const res = await fetch("./laws.json");
    if (res.ok) laws = await res.json();
  } catch {
    // Keep default laws.
  }

  try {
    const saved = await evo.load();
    if (saved) {
      const parsed = JSON.parse(new TextDecoder().decode(saved));
      if (parsed && Array.isArray(parsed.cells)) {
        state = parsed;
      }
    }
  } catch {
    // Start fresh if save is not JSON from this placeholder.
  }

  if (state.divided) {
    evo.filter({ field: laws.filter.field, specimen: laws.filter.specimen });
  } else {
    evo.filter({ field: laws.blank.field, specimen: laws.blank.specimen });
  }

  evo.onSave(() => state);

  canvas.addEventListener("pointerdown", () => {
    if (!state.divided) {
      state.divided = true;
      state.cells = [
        { x: 0.46, y: 0.5, r: 20, phase: 0 },
        { x: 0.54, y: 0.5, r: 20, phase: 2.1 },
      ];
      evo.filter({ field: laws.filter.field, specimen: laws.filter.specimen });
      const cap = document.getElementById("caption");
      if (cap) cap.textContent = "";
    }
  });

  function resize() {
    canvas.width = Math.max(1, window.innerWidth);
    canvas.height = Math.max(1, window.innerHeight);
  }
  window.addEventListener("resize", resize);
  resize();

  let t = 0;
  function draw() {
    t += 0.025;
    const w = canvas.width;
    const h = canvas.height;
    if (state.divided) {
      const g = ctx.createRadialGradient(w / 2, h / 2, 20, w / 2, h / 2, Math.max(w, h) * 0.7);
      g.addColorStop(0, laws.filter.fieldCenter || laws.filter.field);
      g.addColorStop(1, laws.filter.fieldEdge || laws.filter.field);
      ctx.fillStyle = g;
    } else {
      ctx.fillStyle = laws.blank.field;
    }
    ctx.fillRect(0, 0, w, h);

    const ink = state.divided ? laws.filter.specimen : laws.blank.specimen;
    for (const cell of state.cells) {
      const cx = cell.x * w + Math.cos(t + cell.phase) * 4;
      const cy = cell.y * h + Math.sin(t * 1.3 + cell.phase) * 4;
      const r = cell.r + Math.sin(t * 2 + cell.phase) * 1.5;
      ctx.beginPath();
      ctx.arc(cx, cy, r, 0, Math.PI * 2);
      ctx.fillStyle = state.divided ? "rgba(185, 243, 218, 0.2)" : "rgba(23, 48, 47, 0.08)";
      ctx.fill();
      ctx.lineWidth = 2;
      ctx.strokeStyle = ink;
      ctx.stroke();
    }
    requestAnimationFrame(draw);
  }
  requestAnimationFrame(draw);
}

boot();
