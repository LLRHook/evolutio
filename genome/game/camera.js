// Microscope camera: pan, zoom, follow a creature, and stay inside the water.
// Safe to change: zoom limits, damping speed, or initial framing.

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

export class Camera {
  constructor(worldWidth, worldHeight) {
    this.worldWidth = worldWidth;
    this.worldHeight = worldHeight;
    this.viewportWidth = 1400;
    this.viewportHeight = 860;

    this.x = worldWidth * 0.5;
    this.y = worldHeight * 0.5;
    this.zoom = 1;

    this.tx = this.x;
    this.ty = this.y;
    this.tzoom = this.zoom;

    this.followId = null;
    this.reducedMotion = false;
  }

  resize(vw, vh) {
    this.viewportWidth = Math.max(1, vw);
    this.viewportHeight = Math.max(1, vh);
    this.clampTargets();
    this.clampCurrent();
  }

  minZoom() {
    // Fit the whole dish inside the viewport with a slight margin so the edges stay visible.
    const zx = this.viewportWidth / this.worldWidth;
    const zy = this.viewportHeight / this.worldHeight;
    return Math.max(0.35, Math.min(zx, zy) * 0.96);
  }

  fitZoom() {
    const zx = this.viewportWidth / this.worldWidth;
    const zy = this.viewportHeight / this.worldHeight;
    // Intimate microscope framing so creature organelles, rims, and anatomy shine immediately.
    return Math.max(Math.min(zx, zy) * 1.48, Math.sqrt(zx * zy) * 1.32);
  }

  maxZoom() {
    return 9.5;
  }

  setWorldSize(w, h) {
    this.worldWidth = Math.max(320, w);
    this.worldHeight = Math.max(240, h);
    this.clampTargets();
    this.clampCurrent();
  }

  // Frame the single founding cell large and clear in the centre for first light.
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

  // Frame the living dish comfortably after first light or on reset.
  frameWorld(instant = false) {
    this.followId = null;
    this.tx = this.worldWidth * 0.5;
    this.ty = this.worldHeight * 0.5;
    this.tzoom = clamp(this.fitZoom(), this.minZoom(), 2.2);
    this.clampTargets();
    if (instant || this.reducedMotion) {
      this.x = this.tx;
      this.y = this.ty;
      this.zoom = this.tzoom;
    }
  }

  follow(creatureId, wx, wy, radius = 8) {
    this.followId = creatureId;
    this.tx = wx;
    this.ty = wy;
    const desired = clamp(2.8, this.minZoom(), this.maxZoom());
    if (this.tzoom < desired) {
      this.tzoom = desired;
    }
    if (radius > 16) {
      this.tzoom = Math.min(this.tzoom, 2.2);
    }
    this.clampTargets();
  }

  unfollow() {
    this.followId = null;
  }

  panByScreen(dx, dy) {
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
    const before = this.screenToWorld(sx, sy);
    this.tzoom = clamp(this.tzoom * factor, this.minZoom(), this.maxZoom());
    if (this.reducedMotion) {
      this.zoom = this.tzoom;
    }
    const nextZoom = this.tzoom;
    const ox = sx - this.viewportWidth * 0.5;
    const oy = sy - this.viewportHeight * 0.5;
    if (!this.followId) {
      this.tx = before.x - ox / nextZoom;
      this.ty = before.y - oy / nextZoom;
    }
    this.clampTargets();
    if (this.reducedMotion) {
      this.x = this.tx;
      this.y = this.ty;
    }
  }

  clampTargets() {
    this.tzoom = clamp(this.tzoom, this.minZoom(), this.maxZoom());
    const halfW = this.viewportWidth / (2 * this.tzoom);
    const halfH = this.viewportHeight / (2 * this.tzoom);
    const padX = Math.min(this.worldWidth * 0.14, 120);
    const padY = Math.min(this.worldHeight * 0.14, 90);

    if (halfW * 2 >= this.worldWidth + padX * 2) {
      this.tx = this.worldWidth * 0.5;
    } else {
      this.tx = clamp(this.tx, halfW - padX, this.worldWidth - halfW + padX);
    }

    if (halfH * 2 >= this.worldHeight + padY * 2) {
      this.ty = this.worldHeight * 0.5;
    } else {
      this.ty = clamp(this.ty, halfH - padY, this.worldHeight - halfH + padY);
    }
  }

  clampCurrent() {
    this.zoom = clamp(this.zoom, this.minZoom(), this.maxZoom());
    const halfW = this.viewportWidth / (2 * this.zoom);
    const halfH = this.viewportHeight / (2 * this.zoom);
    const padX = Math.min(this.worldWidth * 0.14, 120);
    const padY = Math.min(this.worldHeight * 0.14, 90);
    if (halfW * 2 >= this.worldWidth + padX * 2) {
      this.x = this.worldWidth * 0.5;
    } else {
      this.x = clamp(this.x, halfW - padX, this.worldWidth - halfW + padX);
    }
    if (halfH * 2 >= this.worldHeight + padY * 2) {
      this.y = this.worldHeight * 0.5;
    } else {
      this.y = clamp(this.y, halfH - padY, this.worldHeight - halfH + padY);
    }
  }

  update(dtSec, followPos = null) {
    if (followPos) {
      this.tx = followPos.x;
      this.ty = followPos.y;
      this.clampTargets();
    }
    const alpha = this.reducedMotion ? 1 : 1 - Math.exp(-Math.min(dtSec, 0.1) * 9.5);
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
    return { x: this.tx, y: this.ty, zoom: this.tzoom };
  }

  restore(saved) {
    if (!saved || typeof saved !== "object") return;
    if (Number.isFinite(saved.x) && Number.isFinite(saved.y) && Number.isFinite(saved.zoom)) {
      this.tx = saved.x;
      this.ty = saved.y;
      this.tzoom = saved.zoom;
      this.clampTargets();
      this.x = this.tx;
      this.y = this.ty;
      this.zoom = this.tzoom;
    }
  }
}
