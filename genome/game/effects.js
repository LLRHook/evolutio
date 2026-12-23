// Water event effects and custom visual objects in the water (births, deaths, bites,
// new species, feed taps). This is the obvious small place for wishes that add ripples,
// trails, bubbles, spores, or decorative water effects.
// Safe to change: add new effect types, colours, durations, or radii.

const MAX_EFFECTS = 128;

export class WaterEffects {
  constructor() {
    this.items = [];
    this.buf = new Float32Array(MAX_EFFECTS * 8);
  }

  add(type, wx, wy, nowMs) {
    if (this.items.length >= MAX_EFFECTS) {
      this.items.shift();
    }
    this.items.push({ type, x: wx, y: wy, start: nowMs });
  }

  packInstances(camera, { dpr, nowMs, lightVal, reducedMotion, specimenRgb }) {
    if (this.items.length === 0) return 0;
    let count = 0;
    const alive = [];
    const spec = specimenRgb;

    for (const fx of this.items) {
      const age = nowMs - fx.start;
      const dur =
        fx.type === "spore-wake"
          ? 1450
          : fx.type === "spore"
            ? 780
            : fx.type === "species"
              ? 950
              : fx.type === "death"
                ? 680
                : fx.type === "kill"
                  ? 380
                  : 560;
      if (age >= dur) continue;
      alive.push(fx);

      const t = age / dur;
      const ease = 1 - Math.pow(1 - t, 3);
      const sp = camera.worldToScreen(fx.x, fx.y);
      const sx = sp.x * dpr;
      const sy = sp.y * dpr;
      const baseScale = camera.zoom * dpr;

      let radius = (8 + 20 * ease) * baseScale;
      let thick = 1.6 * dpr;
      let r = spec[0], g = spec[1], b = spec[2];
      let alpha = (1 - t) * (reducedMotion ? 0.26 : 0.48) * Math.max(0.35, lightVal);

      if (fx.type === "spore") {
        // Quiet pale-ivory first-light glow as a drifting spore arrives.
        radius = (4 + 12 * ease) * baseScale;
        thick = 2.6 * dpr;
        r = 0.94; g = 0.98; b = 0.96;
        alpha = Math.sin(t * Math.PI) * (reducedMotion ? 0.34 : 0.58);
      } else if (fx.type === "spore-wake") {
        // Luminous expanding ring in the look of first light as the spore wakes.
        radius = (7 + 44 * ease) * baseScale;
        thick = 2.2 * dpr;
        r = 0.95; g = 0.99; b = 0.97;
        alpha = (1 - t) * (reducedMotion ? 0.42 : 0.74);
      } else if (fx.type === "kill") {
        radius = (5 + 15 * ease) * baseScale;
        r = 1.0; g = 0.85; b = 0.62;
        alpha = (1 - t) * 0.65;
      } else if (fx.type === "death") {
        radius = (6 + 14 * ease) * baseScale;
        alpha = (1 - t) * 0.28;
      } else if (fx.type === "species") {
        radius = (10 + 36 * ease) * baseScale;
        thick = 2.0 * dpr;
        alpha = (1 - t) * 0.62;
      } else if (fx.type === "feed") {
        radius = (10 + 26 * ease) * baseScale;
        alpha = (1 - t) * 0.42;
      }

      const o = count * 8;
      this.buf[o] = sx;
      this.buf[o + 1] = sy;
      this.buf[o + 2] = Math.max(4, radius);
      this.buf[o + 3] = thick;
      this.buf[o + 4] = r;
      this.buf[o + 5] = g;
      this.buf[o + 6] = b;
      this.buf[o + 7] = alpha;
      count++;
      if (count >= MAX_EFFECTS) break;
    }

    this.items = alive;
    return count;
  }
}
