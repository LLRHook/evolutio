// Microscope camera: close default lens (70-110 px creatures, 25-60 in view), slow autonomous
// drift toward lively water until the player takes control, pan/zoom/follow, and dish clamping.
// Safe to change: default zoom scale, drift speed, or zoom bounds.

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

export class Camera {
  constructor(worldWidth, worldHeight) {
    this.worldWidth = worldWidth;
    this.worldHeight = worldHeight;
    this.viewportWidth = 1400;
    this.viewportHeight = 860;

    this.x = worldWidth * 0.5;
    this.y = worldHeight * 0.5;
    this.zoom = 2.6;

    this.tx = this.x;
    this.ty = this.y;
    this.tzoom = this.zoom;

    this.followId = null;
    this.reducedMotion = false;
    this.userControlled = false;
    this._driftTarget = null;
    this._driftRefreshMs = 0;
  }

  resize(vw, vh) {
    this.viewportWidth = Math.max(1, vw);
    this.viewportHeight = Math.max(1, vh);
    this.clampTargets();
    this.clampCurrent();
  }

  // Allows zooming all the way out to see the whole water (including in compact litter lenses).
  minZoom() {
    const zx = this.viewportWidth / this.worldWidth;
    const zy = this.viewportHeight / this.worldHeight;
    const fitWhole = Math.min(zx, zy) * 0.92;
    const compact = Math.min(this.viewportWidth, this.viewportHeight) <= 360;
    return Math.max(compact ? 0.08 : 0.35, fitWhole);
  }

  // Intimate microscope lens: typical evolved creature ~70-110px at 1400x860, ~25-60 in view.
  defaultZoom() {
    const scaleRef = Math.min(this.viewportWidth / 1400, this.viewportHeight / 860);
    const target = 3.25 * clamp(0.68 + scaleRef * 0.32, 0.72, 1.15);
    return clamp(target, this.minZoom() * 1.4, 3.85);
  }

  maxZoom() {
    return 9.5;
  }

  focusFirstCell(cx, cy, radius, instant = true) {
    const minDim = Math.min(this.viewportWidth, this.viewportHeight);
    const targetPx = clamp(minDim * 0.056, 34, 52);
    const z = clamp(targetPx / Math.max(radius, 3), 3.6, 8.2);
    this.tx = cx;
    this.ty = cy + radius * 0.65;
    this.tzoom = z;
    if (instant) {
      this.x = this.tx;
      this.y = this.ty;
      this.zoom = this.tzoom;
    }
  }

  // Finds a lively sunlit cluster of multi-segment creatures so the opening view is never empty.
  findLivelyPoint(world) {
    const count = world.creatures.count;
    if (!count) return { x: this.worldWidth * 0.5, y: this.worldHeight * 0.5 };
    if (count <= 6) {
      let sx = 0, sy = 0;
      for (let i = 0; i < count; i++) {
        sx += world.creatures.x[i];
        sy += world.creatures.y[i];
      }
      return { x: sx / count, y: sy / count };
    }

    const cols = 5, rows = 4;
    const scores = new Float32Array(cols * rows);
    const sumX = new Float32Array(cols * rows);
    const sumY = new Float32Array(cols * rows);
    const cxs = world.creatures.x;
    const cys = world.creatures.y;
    const segs = world.creatures.segmentCount;

    for (let i = 0; i < count; i++) {
      const gx = clamp(Math.floor((cxs[i] / this.worldWidth) * cols), 0, cols - 1);
      const gy = clamp(Math.floor((cys[i] / this.worldHeight) * rows), 0, rows - 1);
      const idx = gy * cols + gx;
      const weight = 1 + Math.min(8, segs[i] || 1) * 0.45;
      scores[idx] += weight;
      sumX[idx] += cxs[i] * weight;
      sumY[idx] += cys[i] * weight;
    }

    let best = 0;
    for (let i = 1; i < scores.length; i++) {
      if (scores[i] > scores[best]) best = i;
    }
    if (scores[best] <= 0) return { x: this.worldWidth * 0.5, y: this.worldHeight * 0.5 };
    return { x: sumX[best] / scores[best], y: sumY[best] / scores[best] };
  }

  // Frames a compact circular dish (e.g. litter preview) on a lively cluster showing ~5-10 creatures.
  frameCluster(world, targetCount = 8, instant = true) {
    this.followId = null;
    if (!world || !world.creatures || world.creatures.count === 0) {
      this.frameWorld(instant, world);
      return;
    }
    const count = world.creatures.count;
    const pt = this.findLivelyPoint(world);
    const cxs = world.creatures.x;
    const cys = world.creatures.y;
    const dists = [];
    for (let i = 0; i < count; i++) {
      dists.push(Math.hypot(cxs[i] - pt.x, cys[i] - pt.y));
    }
    dists.sort((a, b) => a - b);
    const desired = Math.min(count, Math.max(5, targetCount));
    const nthDist = dists[Math.min(dists.length - 1, desired - 1)] || 80;
    // Fit the circle holding ~5-10 creatures cleanly inside the inscribed lens diameter.
    const worldSpan = Math.max(120, nthDist * 2.35);
    const innerPx = Math.max(48, Math.min(this.viewportWidth, this.viewportHeight) * 0.84);
    const z = clamp(innerPx / worldSpan, this.minZoom(), this.defaultZoom());

    this.tx = pt.x;
    this.ty = pt.y;
    this.tzoom = z;
    this.clampTargets();
    if (instant || this.reducedMotion) {
      this.x = this.tx;
      this.y = this.ty;
      this.zoom = this.tzoom;
    }
  }

  frameWorld(instant = false, world = null) {
    this.followId = null;
    const pt = world ? this.findLivelyPoint(world) : { x: this.worldWidth * 0.5, y: this.worldHeight * 0.5 };
    this.tx = pt.x;
    this.ty = pt.y;
    this.tzoom = this.defaultZoom();
    this.clampTargets();
    if (instant || this.reducedMotion) {
      this.x = this.tx;
      this.y = this.ty;
      this.zoom = this.tzoom;
    }
  }

  follow(creatureId, wx, wy, radius = 8) {
    this.userControlled = true;
    this.followId = creatureId;
    this.tx = wx;
    this.ty = wy;
    const desired = clamp(3.1, this.minZoom(), this.maxZoom());
    if (this.tzoom < desired) this.tzoom = desired;
    if (radius > 16) this.tzoom = Math.min(this.tzoom, 2.4);
    this.clampTargets();
  }

  unfollow() {
    this.followId = null;
  }

  panByScreen(dx, dy) {
    this.userControlled = true;
    this.followId = null;
    this.tx -= dx / this.zoom;
    this.ty -= dy / this.zoom;
    this.clampTargets();
    if (this.reducedMotion) {
      this.x = this.tx;
      this.y = this.ty;
    }
  }

  zoomAtScreen(factor, sx, sy) {
    this.userControlled = true;
    const before = this.screenToWorld(sx, sy);
    this.tzoom = clamp(this.tzoom * factor, this.minZoom(), this.maxZoom());
    if (this.reducedMotion) this.zoom = this.tzoom;
    const ox = sx - this.viewportWidth * 0.5;
    const oy = sy - this.viewportHeight * 0.5;
    if (!this.followId) {
      this.tx = before.x - ox / this.tzoom;
      this.ty = before.y - oy / this.tzoom;
    }
    this.clampTargets();
    if (this.reducedMotion) {
      this.x = this.tx;
      this.y = this.ty;
    }
  }

  // Gentle autonomous drift toward lively water or notable events until the player takes control.
  updateAutoDrift(world, events, nowMs, dtSec) {
    if (this.userControlled || this.followId || this.reducedMotion) return;
    if (world.creatures.count < 2) return;

    for (const ev of events) {
      if (ev && (ev.type === "new_species" || ev.type === "kill") && Number.isFinite(ev.x) && Number.isFinite(ev.y)) {
        this._driftTarget = { x: ev.x, y: ev.y };
        this._driftRefreshMs = nowMs;
        break;
      }
    }

    if (!this._driftTarget || nowMs - this._driftRefreshMs > 5000) {
      this._driftTarget = this.findLivelyPoint(world);
      this._driftRefreshMs = nowMs;
    }

    const dx = this._driftTarget.x - this.tx;
    const dy = this._driftTarget.y - this.ty;
    const dist = Math.hypot(dx, dy);
    if (dist > 14) {
      const maxStep = Math.min(dist, 16 * Math.min(dtSec, 0.1));
      this.tx += (dx / dist) * maxStep;
      this.ty += (dy / dist) * maxStep;
      this.clampTargets();
    }
  }

  clampTargets() {
    this.tzoom = clamp(this.tzoom, this.minZoom(), this.maxZoom());
    const halfW = this.viewportWidth / (2 * this.tzoom);
    const halfH = this.viewportHeight / (2 * this.tzoom);
    const padX = Math.min(this.worldWidth * 0.08, 70);
    const padY = Math.min(this.worldHeight * 0.08, 55);

    this.tx = halfW * 2 >= this.worldWidth + padX * 2
      ? this.worldWidth * 0.5
      : clamp(this.tx, halfW - padX, this.worldWidth - halfW + padX);
    this.ty = halfH * 2 >= this.worldHeight + padY * 2
      ? this.worldHeight * 0.5
      : clamp(this.ty, halfH - padY, this.worldHeight - halfH + padY);
  }

  clampCurrent() {
    this.zoom = clamp(this.zoom, this.minZoom(), this.maxZoom());
    const halfW = this.viewportWidth / (2 * this.zoom);
    const halfH = this.viewportHeight / (2 * this.zoom);
    const padX = Math.min(this.worldWidth * 0.08, 70);
    const padY = Math.min(this.worldHeight * 0.08, 55);

    this.x = halfW * 2 >= this.worldWidth + padX * 2
      ? this.worldWidth * 0.5
      : clamp(this.x, halfW - padX, this.worldWidth - halfW + padX);
    this.y = halfH * 2 >= this.worldHeight + padY * 2
      ? this.worldHeight * 0.5
      : clamp(this.y, halfH - padY, this.worldHeight - halfH + padY);
  }

  update(dtSec, followPos = null) {
    if (followPos) {
      this.tx = followPos.x;
      this.ty = followPos.y;
      this.clampTargets();
    }
    const alpha = this.reducedMotion ? 1 : 1 - Math.exp(-Math.min(dtSec, 0.1) * 8.5);
    this.x += (this.tx - this.x) * alpha;
    this.y += (this.ty - this.y) * alpha;
    this.zoom += (this.tzoom - this.zoom) * alpha;
  }

  screenToWorld(sx, sy) {
    return {
      x: this.x + (sx - this.viewportWidth * 0.5) / this.zoom,
      y: this.y + (sy - this.viewportHeight * 0.5) / this.zoom,
    };
  }

  worldToScreen(wx, wy) {
    return {
      x: (wx - this.x) * this.zoom + this.viewportWidth * 0.5,
      y: (wy - this.y) * this.zoom + this.viewportHeight * 0.5,
    };
  }

  visibleBounds(margin = 60) {
    const halfW = this.viewportWidth / (2 * this.zoom) + margin;
    const halfH = this.viewportHeight / (2 * this.zoom) + margin;
    return {
      minX: this.x - halfW,
      maxX: this.x + halfW,
      minY: this.y - halfH,
      maxY: this.y + halfH,
    };
  }

  serialize() {
    return { x: this.tx, y: this.ty, zoom: this.tzoom, userControlled: this.userControlled };
  }

  restore(saved) {
    if (!saved || typeof saved !== "object") return false;
    if (!Number.isFinite(saved.x) || !Number.isFinite(saved.y) || !Number.isFinite(saved.zoom)) return false;
    this.tx = saved.x;
    this.ty = saved.y;
    this.tzoom = saved.zoom;
    this.userControlled = Boolean(saved.userControlled);
    this.clampTargets();
    this.x = this.tx;
    this.y = this.ty;
    this.zoom = this.tzoom;
    return true;
  }
}
