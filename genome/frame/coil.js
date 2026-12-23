// The coil: the entire living interface drawn as a single 2px fern-tip line.
// Handles every state: blank (first light), resting, stirring, open, working,
// asking, waiting-hidden, failed, limit, and no-mind.
// Safe to change: wording, coil proportions, or the quiet actions under the open line.

export function buildCoilPath(cx, cy, radius, turns, tail = "") {
  let d = "";
  const steps = 90;
  for (let i = 0; i <= steps; i++) {
    const t = i / steps;
    const angle = t * turns * Math.PI * 2 + Math.PI * 0.5;
    const rr = radius * (0.1 + 0.9 * t);
    const x = cx + Math.cos(angle) * rr;
    const y = cy + Math.sin(angle) * rr;
    d += (i ? "L" : "M") + x.toFixed(1) + " " + y.toFixed(1);
  }
  return d + (tail || "");
}

export class CoilView {
  constructor(rootEl, liveRegionEl, handlers) {
    this.root = rootEl;
    this.liveRegion = liveRegionEl;
    this.handlers = handlers;

    this.state = "blank";
    this.stage = "blank"; // "blank" | "lit"
    this.sayText = "";
    this.questionText = "";
    this.errorText = "";
    this.suggestions = [];
    this.muted = false;
    this.speedLabel = "Normal";
    this.litterMode = 1;
    this.draft = "";
    this.mindName = null;
    this.pendingWishText = "";
    this.keeperHint = "";

    window.addEventListener("resize", () => this.render());
  }

  announce(text) {
    if (!this.liveRegion || !text) return;
    this.liveRegion.textContent = "";
    requestAnimationFrame(() => {
      if (this.liveRegion) this.liveRegion.textContent = text;
    });
  }

  setStage(stage) {
    this.stage = stage === "blank" ? "blank" : stage === "dividing" ? "dividing" : "lit";
    this.root.dataset.stage = this.stage;
    if (this.stage === "dividing" && (this.state === "blank" || this.state === "resting")) {
      this.root.style.opacity = "0";
      return;
    }
    this.root.style.opacity = "1";
    if (this.stage === "lit" && this.state === "blank") {
      this.state = "resting";
      this.render();
    } else if (this.stage === "blank" && this.state === "resting") {
      this.state = "blank";
      this.render();
    }
  }

  setState(nextState, data = {}) {
    this.state = nextState;
    if (data.sayText !== undefined) this.sayText = data.sayText;
    if (data.questionText !== undefined) this.questionText = data.questionText;
    if (data.errorText !== undefined) this.errorText = data.errorText;
    if (data.suggestions !== undefined) this.suggestions = data.suggestions;
    if (data.pendingWishText !== undefined) this.pendingWishText = data.pendingWishText;
    if (data.keeperHint !== undefined) this.keeperHint = data.keeperHint;
    if (data.draft !== undefined) this.draft = data.draft;

    this.render();

    if (nextState === "working" && this.sayText) this.announce(this.sayText);
    if (nextState === "asking" && this.questionText) this.announce(this.questionText);
    if (nextState === "waiting-hidden") {
      this.announce("Waiting for the window to come back into view before trying this change.");
    }
    if ((nextState === "failed" || nextState === "limit" || nextState === "no-mind") && this.errorText) {
      this.announce(this.errorText);
    }

    if (nextState === "open" || nextState === "asking") {
      requestAnimationFrame(() => {
        const input = this.root.querySelector("#wish-input");
        if (input) input.focus();
      });
    }
  }

  setMeta({ muted, speedLabel, mindName }) {
    if (muted !== undefined) this.muted = Boolean(muted);
    if (speedLabel !== undefined) this.speedLabel = speedLabel;
    if (mindName !== undefined) this.mindName = mindName;
    if (this.state === "open") this.render();
  }

  render() {
    this.root.dataset.state = this.state;
    this.root.dataset.stage = this.stage;
    const width = Math.max(260, Math.min(648, this.root.clientWidth - 32 || 620));

    if (this.state === "blank") {
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <p class="coil-prompt">This is alive. What should it become?</p>
          <form class="coil-form" id="coil-form">
            <div class="coil-line-wrap">
              <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
                <path class="coil-path" d="${buildCoilPath(width - 20, 36, 18, 2, "L0 54")}"/>
              </svg>
              <input id="wish-input" class="coil-input" type="text" autocomplete="off" aria-label="Your wish" placeholder="">
              <button type="submit" class="coil-spiral-btn" id="wish-submit" aria-label="Send wish"></button>
            </div>
          </form>
        </div>
      `;
      this._wireForm((text) => this.handlers.onWish(text, 1));
      return;
    }

    if (this.state === "resting") {
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="false">
          <button type="button" class="coil-hit" id="coil-open-btn" aria-label="Open wish line" aria-expanded="false">
            <svg class="coil-svg" viewBox="0 0 64 58" aria-hidden="true">
              <path class="coil-path" d="${buildCoilPath(32, 34, 18, 2.6)}"/>
            </svg>
          </button>
        </div>
      `;
      const btn = this.root.querySelector("#coil-open-btn");
      if (btn) btn.addEventListener("click", () => this.handlers.onOpen());
      return;
    }

    if (this.state === "stirring") {
      const items = (this.suggestions || [])
        .slice(0, 3)
        .map(
          (w, idx) =>
            `<button type="button" class="coil-suggestion-btn" data-suggest-idx="${idx}">${escapeHtml(w)}</button>`,
        )
        .join("");
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <div class="coil-suggestions" role="group" aria-label="Suggested wishes">${items}</div>
          <button type="button" class="coil-hit stirring" id="coil-open-btn" aria-label="Open wish line" aria-expanded="false">
            <svg class="coil-svg" viewBox="0 0 64 58" aria-hidden="true">
              <path class="coil-path" d="${buildCoilPath(32, 34, 18, 2.4)}"/>
            </svg>
          </button>
          <div class="coil-actions">
            <button type="button" class="quiet-btn" id="action-dismiss">Not now</button>
          </div>
        </div>
      `;
      this.root.querySelectorAll("[data-suggest-idx]").forEach((el) => {
        el.addEventListener("click", () => {
          const idx = Number(el.dataset.suggestIdx);
          const wish = this.suggestions[idx];
          if (wish) this.handlers.onWish(wish, 1);
        });
      });
      const openBtn = this.root.querySelector("#coil-open-btn");
      if (openBtn) openBtn.addEventListener("click", () => this.handlers.onOpen());
      const dismissBtn = this.root.querySelector("#action-dismiss");
      if (dismissBtn) dismissBtn.addEventListener("click", () => this.handlers.onDismiss());
      return;
    }

    if (this.state === "open") {
      const soundText = this.muted ? "Sound off" : "Sound on";
      const threePressed = this.litterMode === 3 ? "true" : "false";
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <form class="coil-form" id="coil-form">
            <div class="coil-line-wrap">
              <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
                <path class="coil-path" d="${buildCoilPath(width - 20, 36, 18, 2, "L0 54")}"/>
              </svg>
              <input id="wish-input" class="coil-input" type="text" autocomplete="off" aria-label="Your wish" placeholder="${this.litterMode === 3 ? "Ask for three versions" : "What should this become?"}">
              <button type="submit" class="coil-spiral-btn" id="wish-submit" aria-label="Send wish"></button>
            </div>
          </form>
          <div class="coil-actions" role="toolbar" aria-label="World actions">
            <button type="button" class="quiet-btn" id="action-litter" aria-pressed="${threePressed}">Three versions</button>
            <button type="button" class="quiet-btn" id="action-lineage">Lineage</button>
            <button type="button" class="quiet-btn" id="action-sound" aria-pressed="${this.muted ? "true" : "false"}">${soundText}</button>
            <button type="button" class="quiet-btn" id="action-slower">Slower</button>
            <button type="button" class="quiet-btn" id="action-faster">Faster</button>
            <button type="button" class="quiet-btn" id="action-minds">Minds</button>
          </div>
        </div>
      `;
      const input = this.root.querySelector("#wish-input");
      if (input && this.draft) input.value = this.draft;
      this._wireForm((text) => {
        const litter = this.litterMode;
        this.litterMode = 1;
        this.handlers.onWish(text, litter);
      });
      this.root.querySelector("#action-litter")?.addEventListener("click", () => {
        const val = (this.root.querySelector("#wish-input")?.value || "").trim();
        if (val) {
          this.litterMode = 1;
          this.draft = "";
          this.handlers.onWish(val, 3);
        } else {
          this.litterMode = this.litterMode === 3 ? 1 : 3;
          this.render();
          this.root.querySelector("#wish-input")?.focus();
        }
      });
      this.root.querySelector("#action-lineage")?.addEventListener("click", () => this.handlers.onOpenLineage());
      this.root.querySelector("#action-sound")?.addEventListener("click", () => this.handlers.onToggleSound());
      this.root.querySelector("#action-slower")?.addEventListener("click", () => this.handlers.onChangeSpeed(-1));
      this.root.querySelector("#action-faster")?.addEventListener("click", () => this.handlers.onChangeSpeed(1));
      this.root.querySelector("#action-minds")?.addEventListener("click", () => this.handlers.onOpenKeeper("minds"));
      return;
    }

    if (this.state === "working") {
      const half = Math.min(180, width * 0.34);
      const cx = width * 0.5 + half * 0.45;
      const tailX = width * 0.5 - half * 0.55;
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <p class="coil-status" id="say-line">${escapeHtml(this.sayText || "Listening to your wish")}</p>
          <div class="coil-line-wrap">
            <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
              <path class="coil-path" d="${buildCoilPath(cx, 34, 20, 2, `L${tailX.toFixed(1)} 54`)}"/>
            </svg>
          </div>
          <div class="coil-actions">
            <button type="button" class="quiet-btn" id="action-stop">Stop</button>
          </div>
        </div>
      `;
      this.root.querySelector("#action-stop")?.addEventListener("click", () => this.handlers.onStop());
      return;
    }

    if (this.state === "asking") {
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <p class="coil-status" id="say-line">${escapeHtml(this.questionText)}</p>
          <form class="coil-form" id="coil-form">
            <div class="coil-line-wrap">
              <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
                <path class="coil-path" d="${buildCoilPath(width - 20, 36, 18, 2, "L0 54")}"/>
              </svg>
              <input id="wish-input" class="coil-input" type="text" autocomplete="off" aria-label="Your answer" placeholder="Answer here">
              <button type="submit" class="coil-spiral-btn" id="wish-submit" aria-label="Send answer"></button>
            </div>
          </form>
          <div class="coil-actions">
            <button type="button" class="quiet-btn" id="action-answer">Answer</button>
            <button type="button" class="quiet-btn" id="action-stop">Stop</button>
          </div>
        </div>
      `;
      this._wireForm((text) => this.handlers.onAnswer(text));
      this.root.querySelector("#action-answer")?.addEventListener("click", () => {
        const val = (this.root.querySelector("#wish-input")?.value || "").trim();
        if (val) this.handlers.onAnswer(val);
      });
      this.root.querySelector("#action-stop")?.addEventListener("click", () => this.handlers.onStop());
      return;
    }

    if (this.state === "waiting-hidden") {
      const half = Math.min(180, width * 0.34);
      const cx = width * 0.5 + half * 0.45;
      const tailX = width * 0.5 - half * 0.55;
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <p class="coil-status" id="say-line">Waiting for the window to come back into view before trying this change.</p>
          <div class="coil-line-wrap">
            <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
              <path class="coil-path" d="${buildCoilPath(cx, 34, 20, 2, `L${tailX.toFixed(1)} 54`)}"/>
            </svg>
          </div>
          <div class="coil-actions">
            <button type="button" class="quiet-btn" id="action-stop">Stop</button>
          </div>
        </div>
      `;
      this.root.querySelector("#action-stop")?.addEventListener("click", () => this.handlers.onStop());
      return;
    }

    if (this.state === "limit") {
      const half = Math.min(180, width * 0.34);
      const cx = width * 0.5 + half * 0.45;
      const tailX = width * 0.5 - half * 0.55;
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <p class="coil-status" id="say-line">${escapeHtml(this.errorText || "Reached the hourly limit for mind calls. Raise it in Limits to continue.")}</p>
          <div class="coil-line-wrap">
            <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
              <path class="coil-path" d="${buildCoilPath(cx, 36, 18, 2, `L${tailX.toFixed(1)} 54`)}"/>
            </svg>
          </div>
          <div class="coil-actions">
            <button type="button" class="quiet-btn" id="action-limits">Open limits</button>
            <button type="button" class="quiet-btn" id="action-dismiss">Dismiss</button>
          </div>
        </div>
      `;
      this.root.querySelector("#action-limits")?.addEventListener("click", () => this.handlers.onOpenKeeper("limits"));
      this.root.querySelector("#action-dismiss")?.addEventListener("click", () => this.handlers.onDismiss());
      return;
    }

    if (this.state === "no-mind") {
      const half = Math.min(180, width * 0.34);
      const cx = width * 0.5 + half * 0.45;
      const tailX = width * 0.5 - half * 0.55;
      const msg = this.keeperHint
        ? this.keeperHint
        : this.pendingWishText
          ? "No mind is connected yet. Your wish is kept and will start as soon as you connect one."
          : "No mind is connected yet. Connect one to shape this world with words.";
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <p class="coil-status" id="say-line">${escapeHtml(msg)}</p>
          <div class="coil-line-wrap">
            <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
              <path class="coil-path" d="${buildCoilPath(cx, 36, 18, 2, `L${tailX.toFixed(1)} 54`)}"/>
            </svg>
          </div>
          <div class="coil-actions">
            <button type="button" class="quiet-btn" id="action-connect-mind">Connect a mind</button>
            <button type="button" class="quiet-btn" id="action-dismiss">${this.pendingWishText ? "Clear saved wish" : "Dismiss"}</button>
          </div>
        </div>
      `;
      this.root.querySelector("#action-connect-mind")?.addEventListener("click", () => this.handlers.onOpenKeeper("minds"));
      this.root.querySelector("#action-dismiss")?.addEventListener("click", () => this.handlers.onClearPendingWish());
      return;
    }

    // Default: "failed" state
    const half = Math.min(180, width * 0.34);
    const cx = width * 0.5 + half * 0.45;
    const tailX = width * 0.5 - half * 0.55;
    this.root.innerHTML = `
      <div class="coil-scrim" data-has-text="true">
        <p class="coil-status" id="say-line">${escapeHtml(this.errorText || "That change could not take hold. Your world is untouched.")}</p>
        <div class="coil-line-wrap">
          <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
            <path class="coil-path" d="${buildCoilPath(cx, 36, 18, 2, `L${tailX.toFixed(1)} 54`)}"/>
          </svg>
        </div>
        <div class="coil-actions">
          <button type="button" class="quiet-btn" id="action-retry">Try again</button>
          <button type="button" class="quiet-btn" id="action-dismiss">Dismiss</button>
        </div>
      </div>
    `;
    this.root.querySelector("#action-retry")?.addEventListener("click", () => this.handlers.onRetry());
    this.root.querySelector("#action-dismiss")?.addEventListener("click", () => this.handlers.onDismiss());
  }

  _wireForm(onSubmit) {
    const form = this.root.querySelector("#coil-form");
    const input = this.root.querySelector("#wish-input");
    if (!form || !input) return;
    input.addEventListener("input", () => {
      this.draft = input.value;
    });
    form.addEventListener("submit", (ev) => {
      ev.preventDefault();
      const text = input.value.trim();
      if (!text) return;
      this.draft = "";
      input.value = "";
      onSubmit(text);
    });
  }
}

function escapeHtml(str) {
  return String(str || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}
