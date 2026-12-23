// Smooth cross-birth game iframe transitions, queued rapid swaps, WCAG contrast-guarded
// Rheinberg filter sync, and capture-phase shortcut forwarding for any same-origin game.
// Safe to change: cross-fade timing or filter CSS variable mapping.

function hexToRgb(hex) {
  const clean = String(hex || "").replace(/^#/, "").trim();
  if (clean.length !== 6) return null;
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b) ? null : [r, g, b];
}

function luminance(rgb) {
  const [r, g, b] = rgb.map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(rgbA, rgbB) {
  const a = luminance(rgbA), b = luminance(rgbB);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

export class StageTransitions {
  constructor({ onToggleCoil, onEscape, onType } = {}) {
    this.active = document.getElementById("game-frame");
    this.staging = document.getElementById("game-staging");
    this.onToggleCoil = onToggleCoil || null;
    this.onEscape = onEscape || null;
    this.onType = onType || null;
    this.lawsCache = null;
    this.swapping = false;
    this.pendingSwap = null;
    this.swapSeq = 0;

    if (this.active) {
      this.active.addEventListener("load", () => {
        this._attachShortcuts(this.active);
        this.tellAway();
      });
    }
  }

  _attachShortcuts(iframe) {
    if (!iframe || !iframe.contentWindow) return;
    try {
      const win = iframe.contentWindow;
      if (win.__evoFrameKeysBound) return;
      win.__evoFrameKeysBound = true;
      win.addEventListener(
        "keydown",
        (ev) => {
          if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === "e") {
            ev.preventDefault();
            ev.stopImmediatePropagation();
            if (this.onToggleCoil) this.onToggleCoil();
          } else if (ev.key === "Escape" && !ev.defaultPrevented) {
            if (this.onEscape) this.onEscape();
          } else if (this.onType?.(ev)) {
            ev.preventDefault();
            ev.stopImmediatePropagation();
          }
        },
        true,
      );
    } catch {
      // Non-fatal if iframe is temporarily about:blank or navigated away.
    }
  }

  setGameInert(flag) {
    if (!this.active) return;
    this.active.inert = Boolean(flag);
    this._followInert(this.active);
    if (this.swapping) this._followInert(this.staging);
  }

  // A game that is just arriving takes over whether the player is away from the one it replaces.
  _followInert(iframe) {
    iframe.inert = this.active.inert;
    if (iframe.inert) iframe.setAttribute("tabindex", "-1");
    else iframe.removeAttribute("tabindex");
    iframe.contentWindow?.postMessage({ type: "evo:away", away: iframe.inert }, location.origin);
  }

  // Lets a game hold still while the player types a wish or looks at earlier versions.
  tellAway() {
    this.sendToGame({ type: "evo:away", away: Boolean(this.active?.inert) });
  }

  async loadLaws() {
    try {
      const res = await fetch("/game/laws.json", { cache: "no-store" });
      if (res.ok) this.lawsCache = await res.json();
    } catch {}
  }

  sendToGame(payload) {
    if (this.active && this.active.contentWindow) {
      this.active.contentWindow.postMessage(payload, location.origin);
    }
  }

  applyFilter(pair) {
    if (!pair || typeof pair !== "object") return;
    const rich = this._resolveRichPair(pair);
    const fieldRgb = hexToRgb(rich.field);
    const specRgb = hexToRgb(rich.specimen);
    let safeField = rich.field;
    let safeSpec = rich.specimen;

    // Enforce >= 4.5:1 WCAG contrast floor so no game filter can hide the frame or coil (S6).
    if (fieldRgb) {
      if (!specRgb || contrastRatio(fieldRgb, specRgb) < 4.5) {
        safeSpec = luminance(fieldRgb) < 0.35 ? "#F2FAF8" : "#142624";
      }
    } else if (specRgb) {
      safeField = luminance(specRgb) > 0.35 ? "#3C0820" : "#E6EBEA";
    } else {
      return;
    }

    const root = document.documentElement.style;
    if (safeField) root.setProperty("--field", safeField);
    root.setProperty("--field-center", rich.fieldCenter || safeField || "");
    root.setProperty("--field-edge", rich.fieldEdge || safeField || "");
    if (safeSpec) root.setProperty("--specimen", safeSpec);
  }

  _resolveRichPair(pair) {
    const laws = this.lawsCache;
    if (!laws) return pair;
    if (laws.filter && laws.filter.field === pair.field) return laws.filter;
    if (laws.blank && laws.blank.field === pair.field) {
      return {
        field: laws.blank.field,
        fieldCenter: "#F1F5F4",
        fieldEdge: "#D9E2E0",
        specimen: laws.blank.specimen,
      };
    }
    const list = Array.isArray(laws.filters) ? laws.filters : [];
    return list.find((f) => f && f.field === pair.field) || pair;
  }

  swapTo(url, onSettled) {
    if (!this.active || !this.staging) {
      if (this.active) this.active.src = url;
      return;
    }
    // Queue rapid consecutive swaps so the newest version always lands (M3).
    if (this.swapping) {
      this.pendingSwap = { url, onSettled };
      return;
    }

    this.swapping = true;
    const seq = ++this.swapSeq;
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const next = this.staging;
    const prev = this.active;
    let finished = false;

    const finishSwap = () => {
      if (finished || seq !== this.swapSeq) return;
      finished = true;
      next.classList.add("incoming", "active");
      next.removeAttribute("aria-hidden");
      this._followInert(next);
      this._attachShortcuts(next);

      const fadeMs = this.pendingSwap ? 20 : reduced ? 120 : 420;
      setTimeout(() => {
        prev.classList.remove("active", "incoming");
        prev.setAttribute("aria-hidden", "true");
        prev.tabIndex = -1;
        prev.inert = false;
        prev.src = "about:blank";

        next.id = "game-frame";
        prev.id = "game-staging";
        next.classList.remove("incoming");
        this.active = next;
        this.staging = prev;
        this.swapping = false;

        if (this.pendingSwap) {
          const queued = this.pendingSwap;
          this.pendingSwap = null;
          this.swapTo(queued.url, queued.onSettled);
        } else if (onSettled) {
          onSettled();
        }
      }, fadeMs);
    };

    next.onload = () => {
      // Also when a slow page arrives after the swap: nothing sent before this reached it.
      if (seq === this.swapSeq) this._followInert(next);
      setTimeout(finishSwap, reduced ? 20 : 90);
    };
    next.src = url;
    setTimeout(finishSwap, 1600);
  }
}
