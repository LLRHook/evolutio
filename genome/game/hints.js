// Quiet discovery hints for a player's first ten minutes.
// Shows one short line near the coil only after stillness, retires each hint permanently
// once performed, never shows more than one per minute after first light, and stays silent in trials.
// Safe to change: wording, stillness thresholds, or hint order.

import { evo } from "/bridge/evo.js";

const PRE_FIRST_LIGHT_DELAY_MS = 3500;
const STILL_DELAY_MS = 6000;
const MIN_GAP_AFTER_LIT_MS = 60_000;
const DISPLAY_MS = 9500;

const LIT_HINTS = [
  { key: "feed", text: "Tap clear water to drop food." },
  { key: "meet", text: "Tap a creature to follow and meet it." },
  { key: "stir", text: "Drag swiftly across the water to stir a current." },
  { key: "light", text: "Press and hold anywhere to gather light." },
];

export class QuietHints {
  constructor(el, seen = []) {
    this.el = el;
    this.done = new Set(Array.isArray(seen) ? seen : []);
    this.lastActivityMs = performance.now();
    this.lastShownMs = -MIN_GAP_AFTER_LIT_MS;
    this.shownAtMs = 0;
    this.activeKey = "";
    this.suppressed = false;
  }

  exportDone() {
    return Array.from(this.done);
  }

  noteActivity(nowMs = performance.now()) {
    this.lastActivityMs = nowMs;
    if (this.activeKey) this.hide();
  }

  markDone(key) {
    if (!key) return;
    this.done.add(key);
    this.lastActivityMs = performance.now();
    if (this.activeKey === key) this.hide();
  }

  setSuppressed(flag) {
    this.suppressed = Boolean(flag);
    if (this.suppressed) this.hide();
  }

  showText(key, text, nowMs = performance.now()) {
    if (!this.el || evo.trial) return;
    this.activeKey = key;
    this.shownAtMs = nowMs;
    this.el.textContent = text;
    this.el.classList.add("visible");
  }

  hide() {
    if (!this.el) return;
    this.activeKey = "";
    this.el.classList.remove("visible");
  }

  update(nowMs, { firstLightDone, following }) {
    if (!this.el || evo.trial) return;
    if (this.suppressed || following) {
      if (this.activeKey) this.hide();
      return;
    }

    if (this.activeKey) {
      if (this.activeKey !== "touch-cell" && nowMs - this.shownAtMs >= DISPLAY_MS) {
        this.hide();
      }
      return;
    }

    if (!firstLightDone) {
      if (!this.done.has("touch-cell") && nowMs - this.lastActivityMs >= PRE_FIRST_LIGHT_DELAY_MS) {
        this.showText("touch-cell", "Touch the cell to begin, or type a wish below.", nowMs);
      }
      return;
    }

    if (nowMs - this.lastActivityMs < STILL_DELAY_MS) return;
    if (nowMs - this.lastShownMs < MIN_GAP_AFTER_LIT_MS) return;

    const next = LIT_HINTS.find((h) => !this.done.has(h.key));
    if (!next) return;
    this.lastShownMs = nowMs;
    this.showText(next.key, next.text, nowMs);
  }
}
