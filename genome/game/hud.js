// On-screen text, goals, scores, and the creature-meeting note.
// This is the obvious small place for wishes that add goals, scores, timers, or captions.
// Safe to change: add counters, progress lines, or custom overlay text inside `#hud`.

export class GameHud {
  constructor() {
    this.hudEl = document.getElementById("hud");
    this.noteEl = document.getElementById("creature-note");
    this.noteNameEl = document.getElementById("creature-name");
    this.noteBodyEl = document.getElementById("creature-body");
    this.noteCloseBtn = document.getElementById("creature-close");
  }

  onClearFollow(handler) {
    if (this.noteCloseBtn) {
      this.noteCloseBtn.addEventListener("click", handler);
    }
  }

  showCreature(desc) {
    if (!desc || !this.noteEl) return;
    this.noteNameEl.textContent = desc.name;
    this.noteBodyEl.textContent = desc.body;
    this.noteEl.classList.add("visible");
    this.noteEl.setAttribute("aria-hidden", "false");
  }

  hideCreature() {
    if (!this.noteEl) return;
    this.noteEl.classList.remove("visible");
    this.noteEl.setAttribute("aria-hidden", "true");
  }

  // Optional goal / score slot for wishes that introduce objectives or counters.
  setStatusText(title, detail = "") {
    if (!this.hudEl) return;
    if (!title && !detail) {
      this.hudEl.textContent = "";
      this.hudEl.classList.remove("visible");
      return;
    }
    this.hudEl.innerHTML = "";
    if (title) {
      const p = document.createElement("p");
      p.className = "hud-title";
      p.textContent = title;
      this.hudEl.appendChild(p);
    }
    if (detail) {
      const p = document.createElement("p");
      p.className = "hud-detail";
      p.textContent = detail;
      this.hudEl.appendChild(p);
    }
    this.hudEl.classList.add("visible");
  }
}
