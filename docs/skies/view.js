import { WorldRenderer } from "game/renderer.js";
import { Camera } from "game/camera.js";
import { BodyGeometryBuilder, FLOATS_PER_CAPSULE } from "game/body-geometry.js";

// If WebGL is unavailable, use the same capsule geometry, joints and motion.
class SoftView {
  constructor(canvas, palette) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    if (!this.ctx) throw new Error("The drawing surface is unavailable.");
    this.palette = palette;
    this.builder = new BodyGeometryBuilder();
  }

  resize(size) {
    const pixels = Math.round(size * Math.min(2, devicePixelRatio || 1));
    if (this.canvas.width !== pixels || this.canvas.height !== pixels) {
      this.canvas.width = this.canvas.height = pixels;
    }
  }

  render(world, camera, state) {
    const ctx = this.ctx, w = this.canvas.width, size = camera.viewportWidth;
    const { fieldCenter, field, fieldEdge, specimen } = this.palette;
    const backdrop = ctx.createRadialGradient(w / 2, w / 2, 0, w / 2, w / 2, w / 2);
    backdrop.addColorStop(0, fieldCenter);
    backdrop.addColorStop(0.7, field);
    backdrop.addColorStop(1, fieldEdge);
    ctx.fillStyle = backdrop;
    ctx.fillRect(0, 0, w, w);
    const count = this.builder.build(world, camera, {
      width: size, height: size, dpr: w / size, timeSec: state.nowMs / 1000, reducedMotion: state.reducedMotion,
    });
    const data = this.builder.buf;
    ctx.lineCap = "round";
    for (let i = 0; i < count * FLOATS_PER_CAPSULE; i += FLOATS_PER_CAPSULE) {
      const ax = data[i], ay = data[i + 1], bx = data[i + 2], by = data[i + 3];
      const radius = Math.max(1, (data[i + 4] + data[i + 5]) / 2);
      const fill = ctx.createRadialGradient(ax - radius / 4, ay - radius / 3, 0, ax, ay, radius);
      fill.addColorStop(0, specimen + "da");
      fill.addColorStop(0.45, specimen + "75");
      fill.addColorStop(0.84, specimen + "38");
      fill.addColorStop(1, specimen);
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      ctx.lineTo(bx, by);
      ctx.lineWidth = radius * 2;
      ctx.strokeStyle = fill;
      ctx.stroke();
      ctx.fillStyle = specimen;
      ctx.beginPath();
      ctx.arc(ax, ay, radius * 0.18, 0, Math.PI * 2);
      ctx.fill();
    }
  }
}

export class Dish {
  constructor(canvas, palette, blank, laws) {
    this.canvas = canvas;
    this.camera = new Camera(laws.world_width, laws.world_height);
    this.camera.reducedMotion = true;
    try {
      this.view = new WorldRenderer(canvas);
      this.view.setPalette(palette, blank);
      canvas.dataset.view = "gl";
    } catch {
      // A failed shader setup can leave the old canvas bound to WebGL.
      this.canvas = canvas.cloneNode(false);
      canvas.replaceWith(this.canvas);
      this.view = new SoftView(this.canvas, palette);
      this.canvas.dataset.view = "soft";
    }
  }

  draw(world, center, nowMs, reducedMotion, refreshFields) {
    const size = Math.max(1, Math.round(this.canvas.getBoundingClientRect().width));
    this.camera.resize(size, size);
    this.camera.x = center.x;
    this.camera.y = center.y;
    this.camera.zoom = size / center.width;
    this.view.resize(size, size);
    this.view.render(world, this.camera, { nowMs, light: 1, reducedMotion, refreshFields });
  }
}

// Both lenses use the same scale and centre. Count off-screen creatures too.
export function frame(worlds) {
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const world of worlds) {
    const x = world.creatures.x, y = world.creatures.y;
    for (let i = 0; i < x.length; i++) {
      x0 = Math.min(x0, x[i]); x1 = Math.max(x1, x[i]);
      y0 = Math.min(y0, y[i]); y1 = Math.max(y1, y[i]);
    }
  }
  if (!Number.isFinite(x0)) return { x: 0, y: 0, width: 200 };
  return { x: (x0 + x1) / 2, y: (y0 + y1) / 2, width: Math.max(180, Math.hypot(x1 - x0, y1 - y0) + 34) };
}
