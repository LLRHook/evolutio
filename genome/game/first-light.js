// First-light progression and live lineage portrait capture.
// Manages the transition from the brightfield founding cell to Rheinberg illumination
// and uploads a real square portrait of each living version (including the first life).
// Safe to change: first-light duration or when a version's portrait is captured.

import { evo } from "/bridge/evo.js";

function easeOutCubic(t) {
  const c = Math.max(0, Math.min(1, t));
  return 1 - Math.pow(1 - c, 3);
}

export class FirstLightController {
  constructor({ initiallyLit, holdView, lifeId = "" }) {
    this.holdView = holdView || "";
    this.lifeId = lifeId || "";
    this.done = Boolean(initiallyLit);
    this.divisionStarted = this.done;
    this.startMs = this.done ? -10000 : 0;
    this.notifiedLit = this.done;
    this.light = this.done ? 1 : 0;
    this.portraitSentCount = 0;
    this.lastPortraitMs = 0;

    if (this.holdView === "blank") {
      this.done = false;
      this.divisionStarted = false;
      this.light = 0;
    } else if (this.holdView === "first") {
      this.done = true;
      this.divisionStarted = true;
      this.light = 0.62;
    }
  }

  get stage() {
    if (this.holdView === "first") return "dividing";
    return this.done ? "lit" : this.divisionStarted ? "dividing" : "blank";
  }

  triggerDivision(postToFrame) {
    if (this.divisionStarted || this.holdView === "blank") return false;
    this.divisionStarted = true;
    postToFrame({ type: "evo:stage", stage: "dividing" });
    return true;
  }

  onDivided(nowMs, { onReveal }) {
    if (this.done) return;
    this.done = true;
    this.startMs = nowMs;
    this.notifiedLit = false;
    onReveal();
  }

  updateLight(nowMs, reducedMotion, postToFrame) {
    if (this.holdView === "blank" || this.holdView === "first") return this.light;
    if (!this.done) {
      this.light = 0;
    } else if (this.startMs > 0) {
      const dur = reducedMotion ? 450 : 2200;
      this.light = easeOutCubic((nowMs - this.startMs) / dur);
      if (!this.notifiedLit && this.light >= 0.92) {
        this.notifiedLit = true;
        postToFrame({ type: "evo:stage", stage: "lit" });
      }
    } else {
      this.light = 1;
    }
    return this.light;
  }

  // Captures a real portrait of the current life once it is lit and settled on living creatures.
  maybeCapturePortrait(nowMs, world, renderer) {
    if (evo.trial || this.holdView || !this.done || this.light < 0.98) return;
    if (world.creatures.count < 2) return;
    if (this.portraitSentCount >= 2) return;
    const minWait = this.portraitSentCount === 0 ? 2200 : 18000;
    if (nowMs - this.lastPortraitMs < minWait) return;
    if (this.startMs > 0 && nowMs - this.startMs < 3200) return;

    this.lastPortraitMs = nowMs;
    this.portraitSentCount++;
    void uploadLivePortrait(renderer, this.lifeId);
  }
}

export async function uploadLivePortrait(renderer, lockedLifeId = "") {
  if (evo.trial) return;
  try {
    const targetLife = lockedLifeId || evo.lifeId || (await evo.ensureLifeId());
    if (!targetLife) return;
    const blob = await renderer.capturePortraitBlob();
    if (!blob || blob.size === 0) return;
    await fetch(`/api/portrait?life=${encodeURIComponent(targetLife)}`, {
      method: "PUT",
      credentials: "same-origin",
      headers: { "content-type": blob.type || "image/webp" },
      body: blob,
    });
  } catch {
    // Non-fatal: portrait will retry on the next milestone.
  }
}
