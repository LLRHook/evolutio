// On-screen text, goals, scores, creature-meeting note, and cannot-open recovery screen.
// This is the obvious small place for wishes that add goals, scores, timers, or captions.
// Safe to change: add counters, progress lines, or custom overlay text inside `#hud`.

export class GameHud {
  constructor() {
    this.hudEl = document.getElementById("hud");
    this.noteEl = document.getElementById("creature-note");
    this.noteNameEl = document.getElementById("creature-name");
    this.noteBodyEl = document.getElementById("creature-body");
    this.noteCloseBtn = document.getElementById("creature-close");
    this.cannotOpenEl = document.getElementById("cannot-open");
    this.cannotOpenMsgEl = document.getElementById("cannot-open-msg");
    this.hideCreature();
  }

  onClearFollow(handler) {
    if (this.noteCloseBtn) this.noteCloseBtn.addEventListener("click", handler);
  }

  showCreature(desc) {
    if (!desc || !this.noteEl) return;
    this.noteNameEl.textContent = desc.name;
    this.noteBodyEl.textContent = desc.body;
    this.noteEl.classList.add("visible");
    this.noteEl.setAttribute("aria-hidden", "false");
    if (this.noteCloseBtn) {
      this.noteCloseBtn.hidden = false;
      this.noteCloseBtn.tabIndex = 0;
    }
  }

  hideCreature() {
    if (!this.noteEl) return;
    this.noteEl.classList.remove("visible");
    this.noteEl.setAttribute("aria-hidden", "true");
    if (this.noteCloseBtn) {
      this.noteCloseBtn.hidden = true;
      this.noteCloseBtn.tabIndex = -1;
    }
  }

  showCannotOpen(reason, { onRetry, onRecovery } = {}) {
    if (!this.cannotOpenEl || !this.cannotOpenMsgEl) return;
    this.cannotOpenMsgEl.textContent =
      reason || "Your saved world could not be opened. Nothing has been overwritten.";
    this.cannotOpenEl.hidden = false;
    const retryBtn = document.getElementById("cannot-open-retry");
    const recBtn = document.getElementById("cannot-open-recovery");
    if (retryBtn && onRetry) retryBtn.onclick = onRetry;
    if (recBtn && onRecovery) recBtn.onclick = onRecovery;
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
