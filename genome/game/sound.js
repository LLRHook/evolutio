// Quiet procedural WebAudio soundscape: soft water and pitched drops for births and deaths.
// Starts silent until the player's first interaction, and never plays during off-screen trials.
// Safe to change: scales, water filter frequency, or event chimes.

import { evo } from "/bridge/evo.js";

const PENTATONIC = [261.63, 293.66, 329.63, 392.0, 440.0, 523.25, 587.33, 659.25];

export class Soundscape {
  constructor() {
    this.ctx = null;
    this.master = null;
    this.waterGain = null;
    this.muted = false;
    this.unlocked = false;
    this.lastBirthMs = 0;
    this.lastDeathMs = 0;
    this.lastSpeciesMs = 0;
  }

  unlock() {
    if (evo.trial || this.unlocked) return;
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtx) return;
    try {
      this.ctx = new AudioCtx();
      this.master = this.ctx.createGain();
      this.master.gain.value = this.muted ? 0 : 0.22;
      this.master.connect(this.ctx.destination);
      this._startWaterBed();
      this.unlocked = true;
    } catch {
      this.ctx = null;
    }
  }

  _startWaterBed() {
    if (!this.ctx || !this.master) return;
    const len = this.ctx.sampleRate * 3;
    const buffer = this.ctx.createBuffer(1, len, this.ctx.sampleRate);
    const data = buffer.getChannelData(0);
    let last = 0;
    for (let i = 0; i < len; i++) {
      const white = Math.random() * 2 - 1;
      last = (last + 0.025 * white) / 1.025;
      data[i] = last * 1.4;
    }
    const src = this.ctx.createBufferSource();
    src.buffer = buffer;
    src.loop = true;

    const filter = this.ctx.createBiquadFilter();
    filter.type = "bandpass";
    filter.frequency.value = 310;
    filter.Q.value = 0.8;

    this.waterGain = this.ctx.createGain();
    this.waterGain.gain.value = 0.075;

    src.connect(filter);
    filter.connect(this.waterGain);
    this.waterGain.connect(this.master);
    src.start();
  }

  setMuted(muted) {
    this.muted = Boolean(muted);
    if (this.master && this.ctx) {
      const now = this.ctx.currentTime;
      this.master.gain.setTargetAtTime(this.muted ? 0 : 0.22, now, 0.06);
    }
  }

  isMuted() {
    return this.muted;
  }

  _drop(freqStart, freqEnd, duration, peak) {
    if (evo.trial || this.muted || !this.ctx || !this.master) return;
    if (this.ctx.state === "suspended") {
      this.ctx.resume().catch(() => {});
    }
    const now = this.ctx.currentTime;
    const osc = this.ctx.createOscillator();
    const gain = this.ctx.createGain();
    osc.type = "sine";
    osc.frequency.setValueAtTime(freqStart, now);
    osc.frequency.exponentialRampToValueAtTime(Math.max(40, freqEnd), now + duration);

    gain.gain.setValueAtTime(0.0001, now);
    gain.gain.linearRampToValueAtTime(peak, now + 0.015);
    gain.gain.exponentialRampToValueAtTime(0.0001, now + duration);

    osc.connect(gain);
    gain.connect(this.master);
    osc.start(now);
    osc.stop(now + duration + 0.02);
  }

  playFirstLight() {
    this._drop(220, 329.63, 0.9, 0.14);
    setTimeout(() => this._drop(329.63, 440, 1.1, 0.11), 220);
  }

  playFeed() {
    this._drop(420, 620, 0.14, 0.08);
  }

  playBirth(speciesId = 1) {
    const now = performance.now();
    if (now - this.lastBirthMs < 240) return;
    this.lastBirthMs = now;
    const base = PENTATONIC[Math.abs(speciesId) % PENTATONIC.length];
    this._drop(base * 0.95, base * 1.18, 0.19, 0.065);
  }

  playDeath() {
    const now = performance.now();
    if (now - this.lastDeathMs < 360) return;
    this.lastDeathMs = now;
    this._drop(210, 138, 0.24, 0.045);
  }

  playNewSpecies() {
    const now = performance.now();
    if (now - this.lastSpeciesMs < 900) return;
    this.lastSpeciesMs = now;
    this._drop(392.0, 587.33, 0.42, 0.09);
    setTimeout(() => this._drop(523.25, 783.99, 0.5, 0.07), 110);
  }
}
