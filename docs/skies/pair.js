import { Vita } from "game/vita.js";

export const duration = 1200;
export const stepsPerSecond = 60;
const interval = 120;

// Each sky has a separate world. Keep one checkpoint per two seconds.
// A completed replay needs at most 119 steps to reach any earlier moment.
class Sky {
  constructor(wasm, start, light) {
    this.wasm = wasm;
    this.light = light;
    this.checkpoints = [start];
    this.world = null;
    this.step = 0;
  }

  async seek(target) {
    const checkpoint = Math.min(Math.floor(target / interval), this.checkpoints.length - 1);
    if (!this.world || this.step > target || this.step < checkpoint * interval) {
      const restored = await Vita.restore(this.checkpoints[checkpoint], null, { wasm: this.wasm });
      this.world?.destroy();
      this.world = restored;
      if (!checkpoint) this.world.laws({ light_intensity: this.light });
      this.step = checkpoint * interval;
    }
    while (this.step < target) {
      const next = Math.min(target, (Math.floor(this.step / interval) + 1) * interval);
      this.world.step(next - this.step);
      this.step = next;
      if (next % interval === 0) {
        this.world.events();
        if (next === this.checkpoints.length * interval) this.checkpoints.push(this.world.snapshot());
      }
    }
    return this.world;
  }

  close() {
    this.world?.destroy();
    this.world = null;
    this.checkpoints.length = 0;
  }
}

export class TwoSkies {
  static async start(wasm, laws, seed, strength) {
    const founder = await Vita.create({ wasm, seed, laws });
    try {
      founder.step(1200);
      const start = founder.snapshot();
      return new TwoSkies(wasm, start, founder.laws().light_intensity, strength);
    } finally {
      founder.destroy();
    }
  }

  constructor(wasm, start, light, strength) {
    this.wasm = wasm;
    this.start = start;
    this.light = light;
    this.left = new Sky(wasm, start, light);
    this.setLight(strength);
  }

  setLight(strength) {
    if (this.right && strength === this.strength) return;
    this.strength = strength;
    this.right?.close();
    this.right = new Sky(this.wasm, this.start, this.light * strength);
  }

  async at(step) {
    if (!Number.isInteger(step) || step < 0 || step > duration) throw new RangeError("Time is out of range.");
    const left = await this.left.seek(step);
    const right = await this.right.seek(step);
    return [left, right];
  }

  close() {
    this.left.close();
    this.right.close();
  }
}
