// The coil: the entire living interface drawn as a single 2px fern-tip line.
// Manages state transitions (including save-held births), screen-reader announcements,
// focus-preserving resizes, auto-growing wrapping input, and event wiring.
// Safe to change: state transitions or keyboard submit rules.

import {
  blankCoilHtml,
  buildCoilPath,
  escapeHtml,
  inputRowHtml,
  openCoilHtml,
  partialCoilHtml,
  restingCoilHtml,
  stirringCoilHtml,
} from "./coil-templates.js";

export { buildCoilPath };

function autoSizeTextarea(el) {
  if (!el) return;
  el.style.height = "auto";
  el.style.height = `${Math.min(124, Math.max(36, el.scrollHeight))}px`;
}

export class CoilView {
  constructor(rootEl, liveRegionEl, handlers) {
    this.root = rootEl;
    this.liveRegion = liveRegionEl;
    this.handlers = handlers;

    this.state = "resting";
    this.stage = "lit";
    this.litLocked = false;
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

    // Preserve focus and draft text across window resizes (M7).
    window.addEventListener("resize", () => this._handleResize());
  }

  _coilWidth() {
    return Math.max(240, Math.min(632, (this.root.clientWidth || 640) - 48));
  }

  _handleResize() {
    const input = this.root.querySelector("#wish-input");
    if (input && (this.state === "open" || this.state === "asking" || this.state === "blank")) {
      const width = this._coilWidth();
      const svg = this.root.querySelector(".coil-input-row .coil-svg");
      const path = svg?.querySelector(".coil-path");
      if (svg && path) {
        svg.setAttribute("viewBox", `0 0 ${width} 58`);
        path.setAttribute("d", buildCoilPath(width - 20, 36, 18, 2, "L0 54"));
      }
      autoSizeTextarea(input);
      this.handlers.onLayoutChange?.();
      return;
    }
    this.render();
  }

  announce(text) {
    if (!this.liveRegion || !text) return;
    this.liveRegion.textContent = "";
    requestAnimationFrame(() => { if (this.liveRegion) this.liveRegion.textContent = text; });
  }

  lockLit() {
    this.litLocked = true;
    this.stage = "lit";
    this.root.dataset.stage = "lit";
    this.root.style.opacity = "1";
    if (this.state === "blank") {
      this.state = "resting";
      this.render();
    }
  }

  setStage(stage) {
    const next = stage === "blank" ? "blank" : stage === "dividing" ? "dividing" : "lit";
    // Once lit, never allow a game to force the frame back to blank (S6).
    if (next === "blank" && this.litLocked) return;
    if (next === "lit") this.litLocked = true;

    this.stage = next;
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
    const isModal = nextState === "open" || nextState === "asking" || nextState === "save-held";
    const isBusy = nextState !== "resting" && nextState !== "blank";
    this.handlers.onCoilActiveChange?.(isModal, isBusy);

    if (nextState === "working" && this.sayText) this.announce(this.sayText);
    if (nextState === "asking" && this.questionText) this.announce(this.questionText);
    if (nextState === "waiting-hidden") {
      this.announce("Waiting for the window to come back into view before trying this change.");
    }
    if ((nextState === "failed" || nextState === "limit" || nextState === "no-mind" || nextState === "save-held") && this.errorText) {
      this.announce(this.errorText);
    }

    if (nextState === "open" || nextState === "asking") {
      requestAnimationFrame(() => {
        const input = this.root.querySelector("#wish-input");
        if (input) { autoSizeTextarea(input); input.focus(); }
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
    const width = this._coilWidth();

    if (this.state === "blank") {
      this.root.innerHTML = blankCoilHtml(width);
      this._wireForm((text) => this.handlers.onWish(text, 1));
      this.root.querySelector("#action-lineage")?.addEventListener("click", () => this.handlers.onOpenLineage());
      this.root.querySelector("#action-minds")?.addEventListener("click", () => this.handlers.onOpenKeeper("minds"));
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "resting") {
      this.root.innerHTML = restingCoilHtml();
      this.root.querySelector("#coil-open-btn")?.addEventListener("click", () => this.handlers.onOpen());
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "stirring") {
      this.root.innerHTML = stirringCoilHtml(this.suggestions);
      this.root.querySelectorAll("[data-suggest-idx]").forEach((el) => {
        el.addEventListener("click", () => {
          const wish = this.suggestions[Number(el.dataset.suggestIdx)];
          if (wish) this.handlers.onWish(wish, 1);
        });
      });
      this.root.querySelector("#coil-open-btn")?.addEventListener("click", () => this.handlers.onOpen());
      this.root.querySelector("#action-dismiss")?.addEventListener("click", () => this.handlers.onDismiss());
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "open") {
      this.root.innerHTML = openCoilHtml(width, { muted: this.muted, litterMode: this.litterMode });
      const input = this.root.querySelector("#wish-input");
      if (input && this.draft) { input.value = this.draft; autoSizeTextarea(input); }
      this._wireForm((text) => { const litter = this.litterMode; this.litterMode = 1; this.handlers.onWish(text, litter); });
      this.root.querySelector("#action-litter")?.addEventListener("click", () => {
        const val = (this.root.querySelector("#wish-input")?.value || "").trim();
        if (val) { this.litterMode = 1; this.draft = ""; this.handlers.onWish(val, 3); }
        else { this.litterMode = this.litterMode === 3 ? 1 : 3; this.render(); this.root.querySelector("#wish-input")?.focus(); }
      });
      this.root.querySelector("#action-lineage")?.addEventListener("click", () => this.handlers.onOpenLineage());
      this.root.querySelector("#action-sound")?.addEventListener("click", () => this.handlers.onToggleSound());
      this.root.querySelector("#action-slower")?.addEventListener("click", () => this.handlers.onChangeSpeed(-1));
      this.root.querySelector("#action-faster")?.addEventListener("click", () => this.handlers.onChangeSpeed(1));
      this.root.querySelector("#action-minds")?.addEventListener("click", () => this.handlers.onOpenKeeper("minds"));
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "asking") {
      this.root.innerHTML = `
        <div class="coil-scrim" data-has-text="true">
          <p class="coil-status" id="say-line">${escapeHtml(this.questionText)}</p>
          ${inputRowHtml(width, { ariaLabel: "Your answer", placeholder: "Answer here" })}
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
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "save-held") {
      this.root.innerHTML = partialCoilHtml(
        width,
        this.errorText || "Could not save your world before opening the new version.",
        `<button type="button" class="quiet-btn" id="action-birth-retry">Try saving again</button>
         <button type="button" class="quiet-btn" id="action-birth-proceed">Open new version anyway</button>`,
      );
      this.root.querySelector("#action-birth-retry")?.addEventListener("click", () => this.handlers.onBirthRetry?.());
      this.root.querySelector("#action-birth-proceed")?.addEventListener("click", () => this.handlers.onBirthProceed?.());
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "working" || this.state === "waiting-hidden") {
      const msg = this.state === "waiting-hidden"
        ? "Waiting for the window to come back into view before trying this change."
        : this.sayText || "Listening to your wish";
      this.root.innerHTML = partialCoilHtml(width, msg, `<button type="button" class="quiet-btn" id="action-stop">Stop</button>`);
      this.root.querySelector("#action-stop")?.addEventListener("click", () => this.handlers.onStop());
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "limit") {
      this.root.innerHTML = partialCoilHtml(
        width,
        this.errorText || "Reached the hourly limit for mind calls. Raise it in Limits to continue.",
        `<button type="button" class="quiet-btn" id="action-limits">Open limits</button>
         <button type="button" class="quiet-btn" id="action-dismiss">Dismiss</button>`,
      );
      this.root.querySelector("#action-limits")?.addEventListener("click", () => this.handlers.onOpenKeeper("limits"));
      this.root.querySelector("#action-dismiss")?.addEventListener("click", () => this.handlers.onDismiss());
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "no-mind") {
      const msg = this.keeperHint
        ? this.keeperHint
        : this.pendingWishText
          ? "No mind is connected yet. Your wish is kept and will start as soon as you connect one."
          : "No mind is connected yet. Connect one to shape this world with words.";
      this.root.innerHTML = partialCoilHtml(
        width,
        msg,
        `<button type="button" class="quiet-btn" id="action-connect-mind">Connect a mind</button>
         <button type="button" class="quiet-btn" id="action-dismiss">${this.pendingWishText ? "Clear saved wish" : "Dismiss"}</button>`,
      );
      this.root.querySelector("#action-connect-mind")?.addEventListener("click", () => this.handlers.onOpenKeeper("minds"));
      this.root.querySelector("#action-dismiss")?.addEventListener("click", () => this.handlers.onClearPendingWish());
      this.handlers.onLayoutChange?.();
      return;
    }

    this.root.innerHTML = partialCoilHtml(
      width,
      this.errorText || "That change could not take hold. Your world is untouched.",
      `<button type="button" class="quiet-btn" id="action-retry">Try again</button>
       <button type="button" class="quiet-btn" id="action-dismiss">Dismiss</button>`,
    );
    this.root.querySelector("#action-retry")?.addEventListener("click", () => this.handlers.onRetry());
    this.root.querySelector("#action-dismiss")?.addEventListener("click", () => this.handlers.onDismiss());
    this.handlers.onLayoutChange?.();
  }

  _wireForm(onSubmit) {
    const form = this.root.querySelector("#coil-form");
    const input = this.root.querySelector("#wish-input");
    if (!form || !input) return;
    const doSubmit = () => {
      const text = input.value.trim();
      if (!text) return;
      this.draft = "";
      input.value = "";
      autoSizeTextarea(input);
      onSubmit(text);
    };
    input.addEventListener("input", () => { this.draft = input.value; autoSizeTextarea(input); this.handlers.onLayoutChange?.(); });
    input.addEventListener("keydown", (ev) => { if (ev.key === "Enter" && !ev.shiftKey) { ev.preventDefault(); doSubmit(); } });
    form.addEventListener("submit", (ev) => { ev.preventDefault(); doSubmit(); });
  }
}
