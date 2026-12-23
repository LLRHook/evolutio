// Real turning points watched from simulation events and population shifts.
// Offers two or three fitting wishes rarely, and never twice for the same milestone.
// Safe to change: cooldown timing, turning-point triggers, or wish wording.

import { evo } from "/bridge/evo.js";

const WISH_SETS = {
  first_leaf: [
    "Make the sunlit patches drift faster",
    "Give the plant-eaters bright seasonal blooms",
    "Shift the water to deep moss and rose",
  ],
  first_eye: [
    "Let the hunters see in the dark",
    "Give the small ones camouflage",
    "Make light shift like passing clouds",
  ],
  first_predator: [
    "Make the hunters leave a trail as they chase",
    "Give prey a burst of speed when startled",
    "Turn the dish into a deep sea night",
  ],
  first_used_tail: [
    "Let me race the fastest swimmers",
    "Add gentle currents for them to ride",
    "Trace ribbons behind every tail",
  ],
  first_shell: [
    "Make armoured shells chime when they bump",
    "Turn the water cold and slow",
    "Let shells shimmer like mother of pearl",
  ],
  first_spike: [
    "Make collisions spark softly in the water",
    "Reward the peaceful grazers with richer light",
    "Give the water a calm sanctuary in the centre",
  ],
  crash: [
    "Bring a gentle rain of food after hard times",
    "Let dormant spores sleep through famine",
    "Warm the water so survivors recover",
  ],
  diversity: [
    "Give each species its own quiet song",
    "Let me watch a family tree of the creatures",
    "Shift the lens to abyssal blue and amber",
  ],
};

export class TurningPoints {
  constructor(seen = []) {
    this.seen = new Set(Array.isArray(seen) ? seen : []);
    this.peakPopulation = 1;
    this.lastOfferTime = 0;
    this.cooldownMs = 45_000;
  }

  exportSeen() {
    return Array.from(this.seen);
  }

  observe(events, world, nowMs, firstLightDone) {
    if (evo.trial || !firstLightDone) return;

    const pop = world.creatures.count;
    if (pop > this.peakPopulation) this.peakPopulation = pop;

    const canOffer = nowMs - this.lastOfferTime >= this.cooldownMs;
    if (!canOffer) return;

    // Prioritize real simulation milestone events.
    for (const ev of events) {
      if (ev && ev.type === "milestone" && ev.kind && WISH_SETS[ev.kind] && !this.seen.has(ev.kind)) {
        this._offer(ev.kind, nowMs);
        return;
      }
    }

    // Population crash after an established bloom.
    if (this.peakPopulation >= 55 && pop <= this.peakPopulation * 0.45 && !this.seen.has("crash")) {
      this._offer("crash", nowMs);
      return;
    }

    // Rich ecosystem diversity.
    if (pop >= 60 && !this.seen.has("diversity")) {
      const livingSpecies = world.species().filter((s) => s.population > 0).length;
      if (livingSpecies >= 6) {
        this._offer("diversity", nowMs);
      }
    }
  }

  _offer(key, nowMs) {
    this.seen.add(key);
    this.lastOfferTime = nowMs;
    evo.suggest(WISH_SETS[key]);
  }
}
