// Example plug-in rule for Evolutio (switched off by default).
// Any .js file placed in game/rules/ loads automatically and runs between simulation steps.
// Set `enabled: true` (or remove the line) to activate a rule.

export default {
  name: "gentle-tide",
  enabled: false,
  every: 24,
  apply(world) {
    const laws = world.laws();
    const w = laws.world_width || 1400;
    const h = laws.world_height || 900;
    const angle = world.time * 0.002;
    world.stir(w * 0.5, h * 0.5, Math.cos(angle) * 0.15, Math.sin(angle) * 0.15);
  },
};
