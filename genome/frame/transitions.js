// Smooth cross-birth game iframe transitions and Rheinberg filter palette sync.
// Loads the incoming version behind the running one and cross-fades like light changing.
// Safe to change: cross-fade timing or filter CSS variable mapping.

export class StageTransitions {
  constructor() {
    this.active = document.getElementById("game-frame");
    this.staging = document.getElementById("game-staging");
    this.lawsCache = null;
    this.swapping = false;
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
    const root = document.documentElement.style;
    if (rich.field) root.setProperty("--field", rich.field);
    root.setProperty("--field-center", rich.fieldCenter || rich.field || "");
    root.setProperty("--field-edge", rich.fieldEdge || rich.field || "");
    if (rich.specimen) root.setProperty("--specimen", rich.specimen);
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
    if (!this.active || !this.staging || this.swapping) {
      if (this.active) this.active.src = url;
      return;
    }
    this.swapping = true;
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const next = this.staging;
    const prev = this.active;
    let finished = false;

    const finishSwap = () => {
      if (finished) return;
      finished = true;
      next.classList.add("incoming", "active");
      next.removeAttribute("aria-hidden");
      next.removeAttribute("tabindex");

      setTimeout(() => {
        prev.classList.remove("active", "incoming");
        prev.setAttribute("aria-hidden", "true");
        prev.tabIndex = -1;
        prev.src = "about:blank";

        next.id = "game-frame";
        prev.id = "game-staging";
        next.classList.remove("incoming");
        this.active = next;
        this.staging = prev;
        this.swapping = false;
        if (onSettled) onSettled();
      }, reduced ? 120 : 420);
    };

    next.onload = () => setTimeout(finishSwap, reduced ? 20 : 90);
    next.src = url;
    setTimeout(finishSwap, 1600);
  }
}
