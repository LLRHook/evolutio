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
    this.saveError = "";
    this.coreFallbackNotice = "";
    this._coreFallbackAcked = false;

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

  // Suggestions nobody touches go away by themselves, so they never sit over the game.
  // The count stops while the window is hidden, and starts again when a pointer or focus is on them.
  _foldWhenIgnored(seconds) {
    let left = seconds;
    this.foldTimer = setInterval(() => {
      if (document.hidden) return;
      if (this.root.matches(":hover") || this.root.contains(document.activeElement)) left = seconds;
      else if (--left <= 0) {
        clearInterval(this.foldTimer);
        this.handlers.onDismiss?.();
      }
    }, 1000);
  }

  // The player is typing, answering or deciding here, so the game must not take keys or run on.
  get isModal() {
    return this.state === "open" || this.state === "asking" || this.state === "save-held";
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
    clearInterval(this.foldTimer);
    if (nextState === "stirring") this._foldWhenIgnored(data.foldAfterSeconds || 25);
    const isBusy = nextState !== "resting" && nextState !== "blank";
    this.handlers.onCoilActiveChange?.(this.isModal, isBusy);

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
        if (input) {
          autoSizeTextarea(input);
          if (!this.root.contains(document.activeElement) || document.activeElement === input) {
            input.focus();
          }
        }
      });
    }
  }

  setSaveError(message) {
    const next = String(message || "").trim();
    if (next === this.saveError) return;
    this.saveError = next;
    this._syncSaveErrorEl();
    if (next) this.announce(next);
    this.handlers.onLayoutChange?.();
  }

  setCoreFallbackNotice(message, onShown) {
    const next = String(message || "").trim();
    if (next === this.coreFallbackNotice) return;
    this.coreFallbackNotice = next;
    this._syncSaveErrorEl();
    if (next) {
      this.announce(next);
      if (!this._coreFallbackAcked && typeof onShown === "function") {
        this._coreFallbackAcked = true;
        requestAnimationFrame(() => onShown());
      }
    }
    this.handlers.onLayoutChange?.();
  }

  _syncSaveErrorEl() {
    if (!this.root) return;
    const scrim = this.root.querySelector(".coil-scrim") || this.root;
    let el = this.root.querySelector("#save-error-note");
    if (!this.saveError) {
      if (el) el.remove();
    } else {
      if (!el) {
        el = document.createElement("p");
        el.id = "save-error-note";
        el.className = "coil-save-error";
        el.setAttribute("role", "status");
        el.setAttribute("aria-live", "polite");
        scrim.appendChild(el);
      } else if (el.parentElement !== scrim) {
        scrim.appendChild(el);
      }
      el.textContent = this.saveError;
    }

    let fb = this.root.querySelector("#core-fallback-note");
    if (!this.coreFallbackNotice) {
      if (fb) fb.remove();
    } else {
      if (!fb) {
        fb = document.createElement("div");
        fb.id = "core-fallback-note";
        fb.className = "coil-fallback-notice";
        fb.setAttribute("role", "status");
        fb.setAttribute("aria-live", "polite");
        const p = document.createElement("p");
        p.className = "coil-fallback-text";
        fb.appendChild(p);
        const actions = document.createElement("div");
        actions.className = "coil-actions";
        const openCoreBtn = document.createElement("button");
        openCoreBtn.type = "button";
        openCoreBtn.id = "action-open-core-notice";
        openCoreBtn.className = "quiet-btn";
        openCoreBtn.textContent = "Open Core";
        openCoreBtn.addEventListener("click", () => this.handlers.onOpenKeeper?.("core"));
        const dismissBtn = document.createElement("button");
        dismissBtn.type = "button";
        dismissBtn.id = "action-dismiss-core-notice";
        dismissBtn.className = "quiet-btn";
        dismissBtn.textContent = "Dismiss";
        dismissBtn.addEventListener("click", () => this.setCoreFallbackNotice(""));
        actions.appendChild(openCoreBtn);
        actions.appendChild(dismissBtn);
        fb.appendChild(actions);
        scrim.appendChild(fb);
      } else if (fb.parentElement !== scrim) {
        scrim.appendChild(fb);
      }
      const p = fb.querySelector(".coil-fallback-text");
      if (p) p.textContent = this.coreFallbackNotice;
    }

    if (scrim.classList?.contains("coil-scrim")) {
      if (this.saveError || this.coreFallbackNotice) {
        scrim.dataset.hasText = "true";
      } else if (this.state === "resting") {
        scrim.dataset.hasText = "false";
      }
    }
  }

  setMeta({ muted, speedLabel, mindName }) {
    if (muted !== undefined) this.muted = Boolean(muted);
    if (speedLabel !== undefined) this.speedLabel = speedLabel;
    if (mindName !== undefined) this.mindName = mindName;
    if (this.state === "open") this.render();
  }

  render() {
    const hadFocus = Boolean(this.root && this.root.contains(document.activeElement));
    const prevFocusId = hadFocus && document.activeElement?.id ? document.activeElement.id : "";
    const preserveFocus = () => {
      if (!hadFocus || !this.root || this.root.contains(document.activeElement)) return;
      const target = (prevFocusId && this.root.querySelector(`#${CSS.escape(prevFocusId)}`))
        || this.root.querySelector("#wish-input, #coil-open-btn, button");
      if (target instanceof HTMLElement) target.focus();
    };
    this.root.dataset.state = this.state;
    this.root.dataset.stage = this.stage;
    const width = this._coilWidth();

    if (this.state === "blank") {
      this.root.innerHTML = blankCoilHtml(width);
      this._wireForm((text) => this.handlers.onWish(text, 1));
      this.root.querySelector("#action-lineage")?.addEventListener("click", () => this.handlers.onOpenLineage());
      this.root.querySelector("#action-minds")?.addEventListener("click", () => this.handlers.onOpenKeeper("minds"));
      this._syncSaveErrorEl();
      preserveFocus();
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "resting") {
      this.root.innerHTML = restingCoilHtml();
      this.root.querySelector("#coil-open-btn")?.addEventListener("click", () => this.handlers.onOpen());
      this._syncSaveErrorEl();
      preserveFocus();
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
      this._syncSaveErrorEl();
      preserveFocus();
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
      this._syncSaveErrorEl();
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
      this._syncSaveErrorEl();
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "save-held") {
      const baseCost = "If you open the new version anyway, your world goes back to its last save.";
      const rawReason = String(this.errorText || this.saveError || "").trim();
      const hasCustomReason = rawReason
        && !rawReason.toLowerCase().includes("could not save your world before opening")
        && !rawReason.toLowerCase().includes("goes back to its last save");
      const heldMsg = hasCustomReason
        ? `Your world could not be saved just now (${rawReason.replace(/\.$/, "")}). ${baseCost}`
        : `Your world could not be saved just now. ${baseCost}`;
      this.root.innerHTML = partialCoilHtml(
        width,
        heldMsg,
        `<button type="button" class="quiet-btn" id="action-birth-retry">Try saving again</button>
         <button type="button" class="quiet-btn" id="action-birth-proceed">Open new version anyway</button>`,
      );
      this.root.querySelector("#action-birth-retry")?.addEventListener("click", () => this.handlers.onBirthRetry?.());
      this.root.querySelector("#action-birth-proceed")?.addEventListener("click", () => this.handlers.onBirthProceed?.());
      this._syncSaveErrorEl();
      this.handlers.onLayoutChange?.();
      return;
    }

    if (this.state === "working" || this.state === "waiting-hidden") {
      const msg = this.state === "waiting-hidden"
        ? "Waiting for the window to come back into view before trying this change."
        : this.sayText || "Listening to your wish";
      this.root.innerHTML = partialCoilHtml(width, msg, `<button type="button" class="quiet-btn" id="action-stop">Stop</button>`);
      this.root.querySelector("#action-stop")?.addEventListener("click", () => this.handlers.onStop());
      this._syncSaveErrorEl();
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
      this._syncSaveErrorEl();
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
      this._syncSaveErrorEl();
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
    this._syncSaveErrorEl();
    this.handlers.onLayoutChange?.();
  }

  /** Before the first light, typing anywhere writes the wish. Returns true when it took the key. */
  typeFirst(ev) {
    if (this.state !== "blank" || this.stage !== "blank" || this.root.inert) return false;
    if (ev.key.length !== 1 || ev.key === " ") return false;
    if (ev.ctrlKey || ev.metaKey || ev.altKey || ev.isComposing) return false;
    const input = this.root.querySelector("#wish-input");
    if (!input || ev.target === input) return false;
    input.focus();
    input.setRangeText(ev.key, input.value.length, input.value.length, "end");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    return true;
  }

  _wireForm(onSubmit) {
    const form = this.root.querySelector("#coil-form");
    const input = this.root.querySelector("#wish-input");
    if (!form || !input) return;
    form.querySelector(".coil-input-row").addEventListener("pointerdown", (ev) => {
      if (ev.target.closest("textarea, button")) return;
      ev.preventDefault();
      input.focus();
    });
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
