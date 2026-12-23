// The lineage: a tree of life growing upward from the first cell.
// Draws branches with the coil's 2px round-cap line, round portraits, and wish words.
// Stays clear and navigable with 1, 10, and 200+ versions.
// Safe to change: spacing, portrait size, or zoom behaviour.

const LEVEL_GAP = 148;
const SIBLING_GAP = 220;

function fallbackPortraitSvg() {
  return `<svg viewBox="0 0 80 80" aria-hidden="true">
    <defs>
      <radialGradient id="cbg" cx="44%" cy="40%" r="60%">
        <stop offset="0%" stop-color="var(--field-center)"/>
        <stop offset="100%" stop-color="var(--field-edge)"/>
      </radialGradient>
    </defs>
    <rect width="80" height="80" fill="url(#cbg)"/>
    <circle cx="40" cy="40" r="19" fill="none" stroke="var(--specimen)" stroke-width="2" opacity="0.82"/>
    <circle cx="45" cy="35" r="5" fill="var(--specimen)" opacity="0.45"/>
    <circle cx="34" cy="45" r="2.5" fill="var(--specimen)" opacity="0.35"/>
  </svg>`;
}

function layoutTree(lives, currentId) {
  const byId = new Map();
  const children = new Map();
  for (const life of lives) {
    byId.set(life.id, life);
    children.set(life.id, []);
  }
  const roots = [];
  for (const life of lives) {
    if (life.parent && children.has(life.parent)) {
      children.get(life.parent).push(life);
    } else {
      roots.push(life);
    }
  }
  if (roots.length === 0 && lives.length > 0) {
    roots.push(lives[0]);
  }

  // Compute living ancestor chain so the main living path is clearly highlighted.
  const livingAncestors = new Set();
  let cur = currentId;
  let guard = 0;
  while (cur && byId.has(cur) && guard++ < 5000) {
    livingAncestors.add(cur);
    cur = byId.get(cur).parent;
  }

  // Order children: put living-path children near the centre, siblings on outer sides.
  for (const list of children.values()) {
    list.sort((a, b) => {
      const aSib = a.fate === "sibling" ? 1 : 0;
      const bSib = b.fate === "sibling" ? 1 : 0;
      if (aSib !== bSib) return aSib - bSib;
      return String(a.at || "").localeCompare(String(b.at || ""));
    });
  }

  const widths = new Map();
  function measure(id, visited) {
    if (visited.has(id)) return 1;
    visited.add(id);
    const kids = children.get(id) || [];
    if (kids.length === 0) {
      widths.set(id, 1);
      return 1;
    }
    let sum = 0;
    for (const k of kids) {
      sum += measure(k.id, visited);
    }
    widths.set(id, Math.max(1, sum));
    return widths.get(id);
  }
  const visitedMeasure = new Set();
  for (const r of roots) measure(r.id, visitedMeasure);

  const nodes = [];
  const edges = [];

  function place(life, depth, leftSlot, visited) {
    if (visited.has(life.id)) return;
    visited.add(life.id);
    const w = widths.get(life.id) || 1;
    const cx = (leftSlot + w * 0.5) * SIBLING_GAP;
    // Grow upward from the first cell at y = 0; unchosen siblings end slightly earlier.
    const yOffset = life.fate === "sibling" ? LEVEL_GAP * 0.34 : 0;
    const cy = -depth * LEVEL_GAP + yOffset;
    const node = {
      life,
      x: cx,
      y: cy,
      depth,
      isLiving: life.id === currentId,
      onLivingPath: livingAncestors.has(life.id),
      isSibling: life.fate === "sibling",
    };
    nodes.push(node);

    let cursor = leftSlot;
    for (const k of children.get(life.id) || []) {
      const kw = widths.get(k.id) || 1;
      place(k, depth + 1, cursor, visited);
      const childNode = nodes.find((n) => n.life.id === k.id);
      if (childNode) {
        edges.push({
          from: node,
          to: childNode,
          isSibling: k.fate === "sibling",
          onLivingPath: livingAncestors.has(k.id),
        });
      }
      cursor += kw;
    }
  }

  let slotCursor = 0;
  const visitedPlace = new Set();
  for (const r of roots) {
    place(r, 0, slotCursor, visitedPlace);
    slotCursor += widths.get(r.id) || 1;
  }

  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
  for (const n of nodes) {
    minX = Math.min(minX, n.x - 90);
    maxX = Math.max(maxX, n.x + 90);
    minY = Math.min(minY, n.y - 95);
    maxY = Math.max(maxY, n.y + 95);
  }
  if (!Number.isFinite(minX)) {
    minX = -100; maxX = 100; minY = -100; maxY = 100;
  }

  return { nodes, edges, bounds: { minX, maxX, minY, maxY } };
}

export class LineageView {
  constructor(overlayEl, { onSelectLife, onClose }) {
    this.el = overlayEl;
    this.onSelectLife = onSelectLife;
    this.onClose = onClose;

    this.isOpen = false;
    this.showStillborn = false;
    this.allLives = [];
    this.currentId = "";
    this.layout = null;

    this.tx = 0;
    this.ty = 0;
    this.scale = 1;
    this.dragging = false;
    this.dragX = 0;
    this.dragY = 0;
    this._refit = null;

    window.addEventListener("resize", () => {
      if (this.isOpen && this._refit) this._refit();
    });
  }

  open(lives, currentId) {
    this.allLives = Array.isArray(lives) ? lives : [];
    this.currentId = currentId || "";
    this.isOpen = true;
    this.el.hidden = false;
    requestAnimationFrame(() => this.el.classList.add("open"));
    this.render();
  }

  close() {
    if (!this.isOpen) return;
    this.isOpen = false;
    this.el.classList.remove("open");
    setTimeout(() => {
      if (!this.isOpen) this.el.hidden = true;
    }, 260);
    this.onClose();
  }

  render() {
    const visibleLives = this.showStillborn
      ? this.allLives
      : this.allLives.filter((l) => l.fate !== "stillborn");
    const stillbornCount = this.allLives.filter((l) => l.fate === "stillborn").length;
    this.layout = layoutTree(visibleLives, this.currentId);

    const livingNode =
      this.layout.nodes.find((n) => n.isLiving) ||
      this.layout.nodes[this.layout.nodes.length - 1] ||
      null;
    const initialCaption = livingNode ? formatNodeCaption(livingNode.life, true) : "";

    this.el.innerHTML = `
      <header class="lineage-bar">
        <div>
          <h2 class="lineage-title">Lineage (${visibleLives.length} ${visibleLives.length === 1 ? "version" : "versions"})</h2>
          <p class="lineage-focus-caption" id="lineage-caption">${escapeHtml(initialCaption)}</p>
        </div>
        <div class="lineage-controls">
          <button type="button" class="quiet-btn" id="lin-fit">Fit all</button>
          <button type="button" class="quiet-btn" id="lin-living">Living version</button>
          <button type="button" class="quiet-btn" id="lin-zoom-in">Closer</button>
          <button type="button" class="quiet-btn" id="lin-zoom-out">Further</button>
          ${stillbornCount > 0 ? `<button type="button" class="quiet-btn" id="lin-stillborn">${this.showStillborn ? "Hide failed" : "Show failed"}</button>` : ""}
          <button type="button" class="quiet-btn" id="lin-close">Close</button>
        </div>
      </header>
      <div class="lineage-viewport" id="lineage-viewport">
        <div class="lineage-stage" id="lineage-stage">
          <svg class="lineage-svg" id="lineage-svg" aria-hidden="true"></svg>
          <div id="lineage-nodes"></div>
        </div>
      </div>
    `;

    const viewport = this.el.querySelector("#lineage-viewport");
    const stage = this.el.querySelector("#lineage-stage");
    const svg = this.el.querySelector("#lineage-svg");
    const nodesHost = this.el.querySelector("#lineage-nodes");
    const captionEl = this.el.querySelector("#lineage-caption");

    // Draw organic curved branches using the coil's 2px round-cap stroke.
    const paths = this.layout.edges.map((e) => {
      const midY = (e.from.y + e.to.y) * 0.5;
      const d = `M ${e.from.x.toFixed(1)} ${e.from.y.toFixed(1)} C ${e.from.x.toFixed(1)} ${midY.toFixed(1)}, ${e.to.x.toFixed(1)} ${midY.toFixed(1)}, ${e.to.x.toFixed(1)} ${e.to.y.toFixed(1)}`;
      const cls = e.isSibling
        ? "lineage-branch sibling"
        : e.onLivingPath
          ? "lineage-branch living-path"
          : "lineage-branch";
      return `<path class="${cls}" d="${d}"/>`;
    });
    svg.innerHTML = paths.join("");

    // Render version nodes.
    const frag = document.createDocumentFragment();
    for (const node of this.layout.nodes) {
      const { life } = node;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "lineage-node" + (node.isLiving ? " living" : "") + (node.isSibling ? " sibling" : "");
      btn.style.left = `${node.x}px`;
      btn.style.top = `${node.y}px`;
      btn.dataset.lifeId = life.id;

      const labelTitle = life.title || (life.by === "first" ? "First light" : "Version");
      const wishLine = node.isLiving
        ? life.wish || "Living now"
        : life.wish || (life.by === "first" ? "The first cell" : life.note || "");
      btn.setAttribute(
        "aria-label",
        `${labelTitle}${node.isLiving ? ", current living version" : ""}. ${wishLine}`,
      );

      const portraitWrap = document.createElement("span");
      portraitWrap.className = "lineage-portrait-wrap";
      const img = document.createElement("img");
      img.alt = "";
      img.loading = "lazy";
      img.decoding = "async";
      img.src = `/api/portrait/${encodeURIComponent(life.id)}`;
      img.addEventListener("error", () => {
        portraitWrap.innerHTML = fallbackPortraitSvg();
      });
      portraitWrap.appendChild(img);

      const label = document.createElement("span");
      label.className = "lineage-node-label";
      label.innerHTML = `<span class="lineage-node-title">${escapeHtml(labelTitle)}</span><span class="lineage-node-wish">${escapeHtml(wishLine)}</span>`;

      btn.append(portraitWrap, label);
      btn.addEventListener("mouseenter", () => {
        if (captionEl) captionEl.textContent = formatNodeCaption(life, node.isLiving);
      });
      btn.addEventListener("focus", () => {
        if (captionEl) captionEl.textContent = formatNodeCaption(life, node.isLiving);
      });
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        if (node.isLiving) {
          this.close();
          return;
        }
        this.onSelectLife(life.id);
      });
      frag.appendChild(btn);
    }
    nodesHost.appendChild(frag);

    const applyTransform = () => {
      stage.style.transform = `translate(${this.tx.toFixed(1)}px, ${this.ty.toFixed(1)}px) scale(${this.scale.toFixed(4)})`;
      viewport.classList.toggle("dense", this.scale < 0.62 && this.layout.nodes.length > 24);
    };

    const fitAll = () => {
      const vw = viewport.clientWidth || window.innerWidth;
      const vh = viewport.clientHeight || window.innerHeight - 90;
      const { minX, maxX, minY, maxY } = this.layout.bounds;
      // Account for node labels extending to the right of portraits.
      const padRight = 140;
      const bw = Math.max(220, maxX - minX + padRight);
      const bh = Math.max(220, maxY - minY);
      const pad = 48;
      this.scale = Math.max(0.14, Math.min(1.1, Math.min((vw - pad * 2) / bw, (vh - pad * 2) / bh)));
      const cx = (minX + maxX + padRight * 0.5) * 0.5;
      const cy = (minY + maxY) * 0.5;
      this.tx = vw * 0.5 - cx * this.scale;
      this.ty = vh * 0.5 - cy * this.scale;
      applyTransform();
    };

    const focusLiving = () => {
      if (!livingNode) {
        fitAll();
        return;
      }
      const vw = viewport.clientWidth || window.innerWidth;
      const vh = viewport.clientHeight || window.innerHeight - 90;
      this.scale = this.layout.nodes.length > 40 ? 0.62 : Math.min(1.0, Math.max(this.scale, 0.8));
      this.tx = vw * 0.46 - livingNode.x * this.scale;
      this.ty = vh * 0.28 - livingNode.y * this.scale;
      applyTransform();
    };

    const defaultFrame = () => {
      if (this.layout.nodes.length > 40) {
        focusLiving();
      } else {
        fitAll();
      }
    };
    this._refit = defaultFrame;

    const zoomBy = (factor, cx, cy) => {
      const next = Math.max(0.12, Math.min(2.2, this.scale * factor));
      const ratio = next / this.scale;
      this.tx = cx - (cx - this.tx) * ratio;
      this.ty = cy - (cy - this.ty) * ratio;
      this.scale = next;
      applyTransform();
    };

    viewport.addEventListener("pointerdown", (ev) => {
      if (ev.target.closest("button")) return;
      this.dragging = true;
      this.dragX = ev.clientX;
      this.dragY = ev.clientY;
      viewport.setPointerCapture(ev.pointerId);
    });
    viewport.addEventListener("pointermove", (ev) => {
      if (!this.dragging) return;
      this.tx += ev.clientX - this.dragX;
      this.ty += ev.clientY - this.dragY;
      this.dragX = ev.clientX;
      this.dragY = ev.clientY;
      applyTransform();
    });
    viewport.addEventListener("pointerup", () => {
      this.dragging = false;
    });
    viewport.addEventListener("pointercancel", () => {
      this.dragging = false;
    });
    viewport.addEventListener(
      "wheel",
      (ev) => {
        ev.preventDefault();
        const rect = viewport.getBoundingClientRect();
        const factor = Math.exp(-Math.max(-140, Math.min(140, ev.deltaY)) * 0.0014);
        zoomBy(factor, ev.clientX - rect.left, ev.clientY - rect.top);
      },
      { passive: false },
    );

    this.el.querySelector("#lin-fit")?.addEventListener("click", fitAll);
    this.el.querySelector("#lin-living")?.addEventListener("click", focusLiving);
    this.el.querySelector("#lin-zoom-in")?.addEventListener("click", () => {
      zoomBy(1.3, (viewport.clientWidth || 800) * 0.5, (viewport.clientHeight || 600) * 0.5);
    });
    this.el.querySelector("#lin-zoom-out")?.addEventListener("click", () => {
      zoomBy(0.76, (viewport.clientWidth || 800) * 0.5, (viewport.clientHeight || 600) * 0.5);
    });
    this.el.querySelector("#lin-stillborn")?.addEventListener("click", () => {
      this.showStillborn = !this.showStillborn;
      this.render();
    });
    this.el.querySelector("#lin-close")?.addEventListener("click", () => this.close());

    requestAnimationFrame(() => {
      defaultFrame();
      this.el.querySelector("#lin-close")?.focus();
    });
  }
}

function formatNodeCaption(life, isLiving) {
  const title = life.title || (life.by === "first" ? "First light" : "Version");
  const prefix = isLiving ? `${title} — living now` : title;
  if (life.wish) return `${prefix}. “${life.wish}”`;
  if (life.note) return `${prefix}. ${life.note}`;
  return prefix;
}

function escapeHtml(str) {
  return String(str || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}
