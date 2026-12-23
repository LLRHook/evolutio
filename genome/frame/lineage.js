// The lineage: upward-growing tree of life drawn with the coil's 2px round-cap line.
// Positions nodes in screen space so labels always stay >= 14px readable at every zoom,
// hides crowded labels by importance, displays real round portraits, and fits 12 versions cleanly.
// Safe to change: zoom framing or portrait fallback styling.

import { layoutLineageTree, resolveVisibleLabels } from "./lineage-layout.js";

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

function escapeHtml(str) {
  return String(str || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function formatNodeCaption(life, isLiving) {
  const title = life.title || (life.by === "first" ? "First light" : "Version");
  const prefix = isLiving ? `${title} — living now` : title;
  if (life.wish) return `${prefix}. “${life.wish}”`;
  if (life.note) return `${prefix}. ${life.note}`;
  return prefix;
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

    // Keep keyboard Tab navigation strictly inside Lineage while open (S10).
    window.addEventListener("keydown", (ev) => {
      if (!this.isOpen || ev.key !== "Tab") return;
      const focusable = Array.from(
        this.el.querySelectorAll('button:not([disabled]):not([hidden]), [href], [tabindex]:not([tabindex="-1"])'),
      ).filter((node) => node instanceof HTMLElement && node.offsetParent !== null);
      if (focusable.length === 0) {
        ev.preventDefault();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (!this.el.contains(active)) {
        ev.preventDefault();
        (ev.shiftKey ? last : first).focus();
      } else if (ev.shiftKey && active === first) {
        ev.preventDefault();
        last.focus();
      } else if (!ev.shiftKey && active === last) {
        ev.preventDefault();
        first.focus();
      }
    }, true);
  }

  open(lives, currentId) {
    const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    this._prevFocus = active && active !== document.body && active !== document.documentElement && !this.el.contains(active)
      ? active
      : null;
    this.allLives = Array.isArray(lives) ? lives : [];
    this.currentId = currentId || "";
    this.isOpen = true;
    this.el.hidden = false;
    this.render();
    this.el.querySelector("#lin-close")?.focus();
    requestAnimationFrame(() => {
      this.el.classList.add("open");
      if (this.isOpen && !this.el.contains(document.activeElement)) {
        this.el.querySelector("#lin-close")?.focus();
      }
    });
  }

  close() {
    if (!this.isOpen) return;
    this.isOpen = false;
    this.el.classList.remove("open");
    setTimeout(() => {
      if (!this.isOpen) this.el.hidden = true;
    }, 260);
    this.onClose();
    const restoreFocus = () => {
      const fallback = document.getElementById("coil-open-btn") || document.getElementById("wish-input");
      if (this._prevFocus && this._prevFocus.isConnected && !this.el.contains(this._prevFocus)) {
        this._prevFocus.focus();
      }
      if ((!document.activeElement || document.activeElement === document.body || this.el.contains(document.activeElement)) && fallback) {
        fallback.focus();
      }
    };
    restoreFocus();
    requestAnimationFrame(() => {
      if (!this.isOpen) restoreFocus();
      this._prevFocus = null;
    });
  }

  render() {
    const visibleLives = this.showStillborn
      ? this.allLives
      : this.allLives.filter((l) => l.fate !== "stillborn");
    const stillbornCount = this.allLives.filter((l) => l.fate === "stillborn").length;
    this.layout = layoutLineageTree(visibleLives, this.currentId);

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
        <svg class="lineage-svg" id="lineage-svg" aria-hidden="true"></svg>
        <div class="lineage-nodes" id="lineage-nodes"></div>
      </div>
    `;

    const viewport = this.el.querySelector("#lineage-viewport");
    const svg = this.el.querySelector("#lineage-svg");
    const nodesHost = this.el.querySelector("#lineage-nodes");
    const captionEl = this.el.querySelector("#lineage-caption");

    // Pre-create branch SVG paths and HTML nodes; updated in screen space on every pan/zoom.
    const edgeEls = this.layout.edges.map((e) => {
      const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
      path.setAttribute(
        "class",
        e.isSibling ? "lineage-branch sibling" : e.onLivingPath ? "lineage-branch living-path" : "lineage-branch",
      );
      svg.appendChild(path);
      return { edge: e, el: path };
    });

    const nodeItems = [];
    const frag = document.createDocumentFragment();
    for (const node of this.layout.nodes) {
      const { life } = node;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "lineage-node" + (node.isLiving ? " living" : "") + (node.isSibling ? " sibling" : "");
      btn.dataset.lifeId = life.id;

      const labelTitle = life.title || (life.by === "first" ? "First light" : "Version");
      const wishLine = node.isLiving
        ? life.wish || "Living now"
        : life.wish || (life.by === "first" ? "The first cell" : life.note || "");
      btn.setAttribute("aria-label", `${labelTitle}${node.isLiving ? ", current living version" : ""}. ${wishLine}`);

      const portraitWrap = document.createElement("span");
      portraitWrap.className = "lineage-portrait-wrap";
      const img = document.createElement("img");
      img.alt = "";
      img.loading = "lazy";
      img.decoding = "async";
      img.src = life.portraitUrl || `/api/portrait/${encodeURIComponent(life.id)}`;
      img.addEventListener("error", () => { portraitWrap.innerHTML = fallbackPortraitSvg(); });
      portraitWrap.appendChild(img);

      const label = document.createElement("span");
      label.className = "lineage-node-label";
      label.innerHTML = `<span class="lineage-node-title">${escapeHtml(labelTitle)}</span><span class="lineage-node-wish">${escapeHtml(wishLine)}</span>`;

      btn.append(portraitWrap, label);
      btn.addEventListener("mouseenter", () => { if (captionEl) captionEl.textContent = formatNodeCaption(life, node.isLiving); });
      btn.addEventListener("focus", () => { if (captionEl) captionEl.textContent = formatNodeCaption(life, node.isLiving); });
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        if (node.isLiving) { this.close(); return; }
        this.onSelectLife(life.id);
      });
      frag.appendChild(btn);
      nodeItems.push({ node, btn, label });
    }
    nodesHost.appendChild(frag);

    const updatePositions = () => {
      const vw = viewport.clientWidth || window.innerWidth;
      const vh = viewport.clientHeight || window.innerHeight - 90;

      for (const { edge, el } of edgeEls) {
        const x1 = this.tx + edge.from.x * this.scale;
        const y1 = this.ty + edge.from.y * this.scale;
        const x2 = this.tx + edge.to.x * this.scale;
        const y2 = this.ty + edge.to.y * this.scale;
        const midY = (y1 + y2) * 0.5;
        el.setAttribute("d", `M ${x1.toFixed(1)} ${y1.toFixed(1)} C ${x1.toFixed(1)} ${midY.toFixed(1)}, ${x2.toFixed(1)} ${midY.toFixed(1)}, ${x2.toFixed(1)} ${y2.toFixed(1)}`);
      }

      const screenNodes = [];
      for (const item of nodeItems) {
        const sx = this.tx + item.node.x * this.scale;
        const sy = this.ty + item.node.y * this.scale;
        const base = item.node.isLiving ? 78 : item.node.isSibling ? 48 : 64;
        const portraitSize = Math.round(Math.max(28, Math.min(86, base * Math.max(0.55, Math.min(1.15, this.scale)))));
        item.btn.style.left = `${sx.toFixed(1)}px`;
        item.btn.style.top = `${sy.toFixed(1)}px`;
        item.btn.style.setProperty("--portrait-size", `${portraitSize}px`);
        screenNodes.push({ node: item.node, sx, sy, portraitSize });
      }

      const labelMap = resolveVisibleLabels(screenNodes, vw, vh);
      for (const item of nodeItems) {
        const info = labelMap.get(item.node.life.id) || { visible: false, side: "right" };
        item.label.classList.toggle("label-hidden", !info.visible);
        item.label.classList.toggle("label-left", info.side === "left");
      }
    };

    const fitAll = () => {
      const vw = viewport.clientWidth || window.innerWidth;
      const vh = viewport.clientHeight || window.innerHeight - 90;
      const { minX, maxX, minY, maxY } = this.layout.bounds;
      const bw = Math.max(240, maxX - minX);
      const bh = Math.max(200, maxY - minY);
      const padX = vw <= 680 ? 52 : 120;
      const padY = 56;
      const fitScale = Math.min((vw - padX * 2) / bw, (vh - padY * 2) / bh);
      this.scale = Math.max(0.16, Math.min(1.18, fitScale));
      const cx = (minX + maxX) * 0.5;
      const cy = (minY + maxY) * 0.5;
      this.tx = vw * 0.48 - cx * this.scale;
      this.ty = vh * 0.5 - cy * this.scale;
      updatePositions();
    };

    const focusLiving = () => {
      if (!livingNode) return fitAll();
      const vw = viewport.clientWidth || window.innerWidth;
      const vh = viewport.clientHeight || window.innerHeight - 90;
      this.scale = this.layout.nodes.length > 40 ? 0.72 : Math.min(1.0, Math.max(this.scale, 0.85));
      this.tx = vw * 0.44 - livingNode.x * this.scale;
      this.ty = vh * 0.24 - livingNode.y * this.scale;
      updatePositions();
    };

    const defaultFrame = () => {
      if (this.layout.nodes.length > 40) focusLiving();
      else fitAll();
    };
    this._refit = defaultFrame;

    const zoomBy = (factor, cx, cy) => {
      const next = Math.max(0.14, Math.min(2.2, this.scale * factor));
      const ratio = next / this.scale;
      this.tx = cx - (cx - this.tx) * ratio;
      this.ty = cy - (cy - this.ty) * ratio;
      this.scale = next;
      updatePositions();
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
      updatePositions();
    });
    viewport.addEventListener("pointerup", () => { this.dragging = false; });
    viewport.addEventListener("pointercancel", () => { this.dragging = false; });
    viewport.addEventListener(
      "wheel",
      (ev) => {
        ev.preventDefault();
        const rect = viewport.getBoundingClientRect();
        zoomBy(Math.exp(-Math.max(-140, Math.min(140, ev.deltaY)) * 0.0014), ev.clientX - rect.left, ev.clientY - rect.top);
      },
      { passive: false },
    );

    this.el.querySelector("#lin-fit")?.addEventListener("click", fitAll);
    this.el.querySelector("#lin-living")?.addEventListener("click", focusLiving);
    this.el.querySelector("#lin-zoom-in")?.addEventListener("click", () => zoomBy(1.3, (viewport.clientWidth || 800) * 0.5, (viewport.clientHeight || 600) * 0.5));
    this.el.querySelector("#lin-zoom-out")?.addEventListener("click", () => zoomBy(0.76, (viewport.clientWidth || 800) * 0.5, (viewport.clientHeight || 600) * 0.5));
    this.el.querySelector("#lin-stillborn")?.addEventListener("click", () => { this.showStillborn = !this.showStillborn; this.render(); });
    this.el.querySelector("#lin-close")?.addEventListener("click", () => this.close());

    requestAnimationFrame(() => {
      defaultFrame();
      if (this.isOpen && !this.el.contains(document.activeElement)) {
        this.el.querySelector("#lin-close")?.focus();
      }
    });
  }
}
