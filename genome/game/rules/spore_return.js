// Plug-in rule: life never ends for good.
// When a lit world has had zero living creatures for a few seconds, a quiet founding spore
// drifts into the water in the luminous look of first light and wakes a new lineage.
// Stays silent before and during first light (including trials that begin before first light).
// Safe to change: set `enabled: false` or delete this file if a player wishes extinction to stay final.

const FOUNDING_SPORE = {
  segments: [
    {
      parent: 0,
      kind: "body",
      radius: 7,
      angle: 0,
      spacing: 0.78,
      stiffness: 1,
      muscle_channel: 0,
      muscle_gain: 0.5,
      mirror: false,
      mirror_phase: 1,
      repeat: 1,
      scale: 0.85,
      bend: 0,
      radial: 1,
      repeat_on: false,
    },
  ],
  brain: {
    hidden: 4,
    leak: [0.35, 0.25, 0.55, 0.18],
    bias: [0, 0, 0, 0],
    w_in: new Array(56).fill(0),
    w_rec: new Array(16).fill(0),
    w_out: new Array(16).fill(0),
    out_bias: [0, 0, 0, 0],
  },
  hue: 0.44,
  hue_shift: 0.03,
  child_share: 0.45,
};

const WAIT_BEFORE_DRIFT_MS = 1800;
const DRIFT_DURATION_MS = 1400;

let emptySinceMs = 0;
let drifting = null;

function clamp(v, lo, hi) {
  return v < lo ? lo : v > hi ? hi : v;
}

export default {
  name: "spore-return",
  every: 4,
  enabled: true,

  apply(world, ctx) {
    if (!ctx || !ctx.firstLightDone) {
      emptySinceMs = 0;
      drifting = null;
      return;
    }

    if (world.creatures.count > 0) {
      emptySinceMs = 0;
      drifting = null;
      return;
    }

    const nowMs = Number(ctx.nowMs) || performance.now();
    if (!emptySinceMs) {
      emptySinceMs = nowMs;
      return;
    }

    if (!drifting) {
      if (nowMs - emptySinceMs < WAIT_BEFORE_DRIFT_MS) return;
      const laws = world.laws();
      const w = laws.world_width || 1400;
      const h = laws.world_height || 900;
      const cx = ctx.camera ? ctx.camera.x : w * 0.5;
      const cy = ctx.camera ? ctx.camera.y : h * 0.5;
      const tx = clamp(cx, 160, w - 160);
      const ty = clamp(cy, 140, h - 140);
      drifting = {
        startMs: nowMs,
        lastPulseMs: 0,
        sx: tx - 28,
        sy: ty - 18,
        tx,
        ty,
      };
    }

    const t = clamp((nowMs - drifting.startMs) / DRIFT_DURATION_MS, 0, 1);
    const ease = 1 - Math.pow(1 - t, 3);
    const x = drifting.sx + (drifting.tx - drifting.sx) * ease;
    const y = drifting.sy + (drifting.ty - drifting.sy) * ease;

    if (ctx.effects && nowMs - drifting.lastPulseMs >= 260) {
      drifting.lastPulseMs = nowMs;
      ctx.effects.add("spore", x, y, nowMs);
    }

    if (t >= 1) {
      world.spawn(FOUNDING_SPORE, drifting.tx, drifting.ty);
      world.feed(drifting.tx, drifting.ty, 2.2);
      ctx.effects?.add("spore-wake", drifting.tx, drifting.ty, nowMs);
      ctx.onSporeWake?.();
      emptySinceMs = 0;
      drifting = null;
    }
  },
};
