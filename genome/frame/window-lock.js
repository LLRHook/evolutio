// Single-active-window guard using Web Locks + BroadcastChannel.
// Ensures two tabs/windows on the same play origin never step and overwrite the same save.
// The inactive window pauses its game iframe and offers a one-click "Play in this window" takeover.
// Safe to change: wording or takeover settle delay.

const LOCK_NAME = "evolutio-active-window";
const CHANNEL_NAME = "evolutio-window-lock";

export class WindowLock {
  constructor(overlayEl, { onActivate, onPauseForYield, onYielded }) {
    this.el = overlayEl;
    this.onActivate = onActivate;
    this.onPauseForYield = onPauseForYield;
    this.onYielded = onYielded;
    this.id = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    this.active = false;
    this._releaseLock = null;
    this._channel = typeof BroadcastChannel !== "undefined" ? new BroadcastChannel(CHANNEL_NAME) : null;

    if (this._channel) {
      this._channel.addEventListener("message", (ev) => {
        const msg = ev.data;
        if (!msg || msg.from === this.id) return;
        if (msg.type === "takeover" && this.active) {
          void this._yieldToOther("This world moved to another window.");
        }
      });
    }
  }

  async start() {
    if (typeof navigator === "undefined" || !navigator.locks) {
      this.active = true;
      this.onActivate();
      return true;
    }

    return new Promise((resolveStart) => {
      navigator.locks
        .request(LOCK_NAME, { ifAvailable: true }, (lock) => {
          if (!lock) {
            this.active = false;
            this.onYielded();
            this.showOverlay("This world is already open in another window.");
            resolveStart(false);
            return;
          }
          this.active = true;
          this.hideOverlay();
          this.onActivate();
          resolveStart(true);
          return new Promise((release) => {
            this._releaseLock = release;
          });
        })
        .catch(() => {
          this.active = true;
          this.hideOverlay();
          this.onActivate();
          resolveStart(true);
        });
    });
  }

  async _yieldToOther(message) {
    this.active = false;
    try {
      await this.onPauseForYield();
    } catch {}
    this.showOverlay(message);
    if (this._releaseLock) {
      const release = this._releaseLock;
      this._releaseLock = null;
      release();
    }
  }

  async takeOver() {
    if (this.active) return;
    if (this._channel) {
      this._channel.postMessage({ type: "takeover", from: this.id });
    }
    if (typeof navigator === "undefined" || !navigator.locks) {
      this.active = true;
      this.hideOverlay();
      this.onActivate();
      return;
    }
    void navigator.locks.request(LOCK_NAME, () => {
      this.active = true;
      this.hideOverlay();
      this.onActivate();
      return new Promise((resolve) => {
        this._releaseLock = resolve;
      });
    });
  }

  showOverlay(message) {
    if (!this.el) return;
    this.el.hidden = false;
    this.el.innerHTML = `
      <p class="window-lock-msg">${escapeHtml(message)}</p>
      <button type="button" class="window-lock-btn" id="window-lock-takeover">Play in this window</button>
    `;
    this.el.querySelector("#window-lock-takeover")?.addEventListener("click", () => void this.takeOver());
    requestAnimationFrame(() => {
      this.el.classList.add("open");
      this.el.querySelector("#window-lock-takeover")?.focus();
    });
  }

  hideOverlay() {
    if (!this.el) return;
    this.el.classList.remove("open");
    this.el.hidden = true;
    this.el.innerHTML = "";
  }
}

function escapeHtml(str) {
  return String(str || "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}
