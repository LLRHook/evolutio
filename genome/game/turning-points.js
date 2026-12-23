// Real turning points watched from simulation events and population shifts.
// Queues milestone invitations so none are lost during initial quiet time or cooldowns,
// and never offers the same milestone twice.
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
  constructor(saved = null) {
    const seenList = Array.isArray(saved) ? saved : Array.isArray(saved?.seen) ? saved.seen : [];
    const queueList = Array.isArray(saved?.queue) ? saved.queue : [];
    this.seen = new Set(seenList);
    this.queue = queueList.filter((k) => WISH_SETS[k] && !this.seen.has(k));
    this.peakPopulation = 1;
    this.litSinceMs = 0;
    this.lastOfferTime = 0;
    this.initialDelayMs = 20_000;
    this.cooldownMs = 45_000;
  }

  exportState() {
    return { seen: Array.from(this.seen), queue: [...this.queue] };
  }

  exportSeen() {
    return Array.from(this.seen);
  }

  _enqueue(key) {
    if (!WISH_SETS[key] || this.seen.has(key) || this.queue.includes(key)) return;
    this.queue.push(key);
  }

  observe(events, world, nowMs, firstLightDone, coilBusy = false) {
    if (evo.trial || !firstLightDone) return;
    if (!this.litSinceMs) this.litSinceMs = nowMs;

    const pop = world.creatures.count;
    if (pop > this.peakPopulation) this.peakPopulation = pop;

    // Always capture earned milestones into the queue so none are dropped during cooldowns or busy coil states.
    for (const ev of events) {
      if (ev && ev.type === "milestone" && ev.kind && WISH_SETS[ev.kind]) {
        this._enqueue(ev.kind);
      }
    }

    if (this.peakPopulation >= 55 && pop <= this.peakPopulation * 0.45) {
      this._enqueue("crash");
    }

    if (pop >= 60 && !this.seen.has("diversity") && !this.queue.includes("diversity")) {
      const livingSpecies = world.species().filter((s) => s.population > 0).length;
      if (livingSpecies >= 6) this._enqueue("diversity");
    }

    if (this.queue.length === 0 || coilBusy) return;
    const ready =
      this.lastOfferTime === 0
        ? nowMs - this.litSinceMs >= this.initialDelayMs
        : nowMs - this.lastOfferTime >= this.cooldownMs;
    if (!ready) return;

    const nextKey = this.queue.shift();
    if (!nextKey || this.seen.has(nextKey)) return;
    this.seen.add(nextKey);
    this.lastOfferTime = nowMs;
    evo.suggest(WISH_SETS[nextKey]);
  }
}
