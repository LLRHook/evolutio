// Wish lifecycle, kernel held-wish persistence (S4), held-birth recovery (B2),
// fresh first-light determination (B3), and SSE event routing.
// Safe to change: status messages or error classification.

import { evo } from "/bridge/evo.js";

const isLimitError = (msg) => {
  const s = String(msg || "").toLowerCase();
  return s.includes("hourly limit") || s.includes("limit of ") || s.includes("429");
};

const isNoMindError = (msg) => String(msg || "").toLowerCase().includes("no mind is connected");

export class WishFlow {
  constructor({ coil, lineage, litter, trials, stage, onGameSettled }) {
    this.coil = coil;
    this.lineage = lineage;
    this.litter = litter;
    this.trials = trials;
    this.stage = stage;
    this.onGameSettled = onGameSettled;

    this.currentLife = "";
    this.activeWishId = "";
    this.lastWishText = "";
    this.lastWishLitter = 1;
    this.mindConnected = false;
    this.mindName = null;
    this.mode = "serve";
    this.lastRealSayAt = 0;
    this.isFresh = false;
  }

  wireEvents() {
    evo.on("say", (ev) => {
      if (!ev || !ev.text) return;
      if (this.coil.state === "waiting-hidden" && ev.text.toLowerCase().includes("visible")) return;
      if (ev.auto && this.lastRealSayAt > 0 && Date.now() - this.lastRealSayAt < 20000) return;
      if (!ev.auto) this.lastRealSayAt = Date.now();
      if (this.coil.state !== "asking" && this.coil.state !== "save-held") {
        this.coil.setState("working", { sayText: ev.text });
      }
    });

    evo.on("ask", (ev) => {
      if (!ev) return;
      if (ev.wish) this.activeWishId = ev.wish;
      this.coil.setState("asking", { questionText: ev.text || "The mind has a question for you." });
    });

    evo.on("trial", (ev) => { if (ev && ev.url) this.trials.run(ev.url); });

    evo.on("litter", (ev) => {
      this.trials.clear();
      if (ev && ev.wish) this.activeWishId = ev.wish;
      // Open first: the resting coil then knows the player is away from the game.
      this.litter.open(this.activeWishId, (ev && ev.candidates) || []);
      this.coil.setState("resting");
    });

    evo.on("born", (ev) => {
      this.trials.clear();
      this.litter.close();
      this.activeWishId = "";
      this.lastRealSayAt = 0;
      this.isFresh = false;
      this.coil.lockLit();
      if (ev && ev.life) this.currentLife = ev.life;
      if (ev && ev.note) this.coil.announce(ev.note);
      if (ev && ev.reloadFrame) { location.reload(); return; }
      this.coil.setState("resting");
      this.stage.swapTo(`/game/?v=${Date.now()}`, this.onGameSettled);
    });

    evo.on("returned", (ev) => {
      this.trials.clear();
      this.litter.close();
      this.lineage.close();
      this.activeWishId = "";
      this.isFresh = false;
      this.coil.lockLit();
      if (ev && ev.life) this.currentLife = ev.life;
      if (ev && ev.reason) this.coil.setState("failed", { errorText: ev.reason });
      else this.coil.setState("resting");
      if (ev && ev.reloadFrame) { location.reload(); return; }
      this.stage.swapTo(`/game/?v=${Date.now()}`, this.onGameSettled);
    });

    evo.on("hand", (ev) => {
      this.trials.clear();
      if (ev && ev.ok) {
        if (ev.life) this.currentLife = ev.life;
        this.isFresh = false;
        this.coil.lockLit();
        this.coil.announce("Loaded your file changes.");
        if (ev.reloadFrame) { location.reload(); return; }
        this.coil.setState("resting");
        this.stage.swapTo(`/game/?v=${Date.now()}`, this.onGameSettled);
      } else if (ev && ev.reason) {
        this.coil.setState("failed", { errorText: `Your file change could not load: ${ev.reason}` });
      }
    });

    evo.on("failed", (ev) => {
      this.trials.clear();
      this.litter.close();
      this.activeWishId = "";
      this.lastRealSayAt = 0;
      const reason = (ev && ev.reason) || "Could not complete that wish.";
      if (reason === "Stopped.") this.coil.setState("resting");
      else if (isLimitError(reason)) this.coil.setState("limit", { errorText: reason });
      else if (isNoMindError(reason)) {
        this.mindConnected = false;
        if (this.lastWishText) void evo.setHeldWish(this.lastWishText, this.lastWishLitter);
        this.coil.setState("no-mind", { pendingWishText: this.lastWishText, errorText: reason });
      } else {
        this.coil.setState("failed", { errorText: reason });
      }
    });

    evo.on("status", (ev) => {
      if (!ev || typeof ev !== "object") return;
      if (ev.life) this.currentLife = ev.life;
      if (ev.fresh === false) { this.isFresh = false; this.coil.lockLit(); }
      if ("saveError" in ev) this.coil.setSaveError(ev.saveError || "");
      if (ev.coreFallbackNotice) {
        this.coil.setCoreFallbackNotice(ev.coreFallbackNotice, () => void evo.ackCoreFallback());
      }
      if (ev.saveRequest) this.stage.sendToGame({ type: "evo:save-request", id: ev.request || ev.saveRequestId || ev.wish || "" });
      if (ev.phase === "waiting-visible") this.coil.setState("waiting-hidden");
      if (ev.phase === "save-held") {
        this.coil.setState("save-held", {
          errorText: ev.reason || ev.saveError || this.coil.saveError || "",
        });
      }
      if ("mind" in ev) {
        const wasConnected = this.mindConnected;
        this.mindConnected = Boolean(ev.mind && ev.mind.name);
        this.mindName = this.mindConnected ? ev.mind.name : null;
        if (this.mindConnected && !wasConnected) void this.maybeFlushPending();
      }
    });

    evo.on("suggest", (wishes) => {
      if (!Array.isArray(wishes) || wishes.length === 0) return;
      if (this.coil.state === "resting" && !this.lineage.isOpen && !this.litter.isOpen) {
        this.coil.setState("stirring", { suggestions: wishes });
        this.coil.announce(`A turning point arrived. ${wishes.length} wishes suggested.`);
      }
    });

    evo.on("filter", (pair) => this.stage.applyFilter(pair));
  }

  async resolveHeldBirth(action) {
    this.coil.setState("working", {
      sayText: action === "retry" ? "Trying to save your world again" : "Opening the new version",
    });
    try {
      await evo.birth(action);
    } catch (err) {
      this.coil.setState("save-held", {
        errorText: (err && err.message) || "Could not complete that birth yet.",
      });
    }
  }

  async submitWish(text, litterCount = 1, { continueLast = false } = {}) {
    const clean = String(text || "").trim();
    if (!clean) return;
    this.lastWishText = clean;
    this.lastWishLitter = litterCount === 3 ? 3 : 1;
    this.lastRealSayAt = 0;

    if (this.coil.stage === "blank") {
      this.stage.sendToGame({ type: "evo:first-light" });
      this.coil.lockLit();
    }

    if (!this.mindConnected) await this.refreshStatus();

    if (!this.mindConnected) {
      await evo.setHeldWish(clean, this.lastWishLitter);
      this.coil.setState("no-mind", {
        pendingWishText: clean,
        keeperHint: "",
        errorText: "No mind is connected yet. Your wish is kept and will start as soon as you connect one.",
      });
      return;
    }

    this.coil.setState("working", {
      sayText: continueLast
        ? "Continuing from your last attempt"
        : this.lastWishLitter === 3
          ? "Growing three versions of your wish"
          : "Listening to your wish",
    });
    try {
      const res = await evo.wish(clean, { litter: this.lastWishLitter, continueLast });
      this.activeWishId = res.wish || "";
      await evo.clearHeldWish();
    } catch (err) {
      const msg = (err && err.message) || "Could not send that wish.";
      if (isLimitError(msg)) this.coil.setState("limit", { errorText: msg });
      else if (isNoMindError(msg)) {
        this.mindConnected = false;
        await evo.setHeldWish(clean, this.lastWishLitter);
        this.coil.setState("no-mind", { pendingWishText: clean, errorText: msg });
      } else {
        this.coil.setState("failed", { errorText: msg });
      }
    }
  }

  async retryLastWish() {
    if (!this.lastWishText) return;
    await this.submitWish(this.lastWishText, this.lastWishLitter, { continueLast: true });
  }

  async openKeeper(page) {
    try {
      const res = await evo.openKeeper(page);
      if (!res.opened) {
        const hint =
          page === "limits"
            ? "Open the Keeper link printed in your terminal to change Limits."
            : "Open the Keeper link printed in your terminal to connect a mind.";
        if (this.coil.state === "no-mind") this.coil.setState("no-mind", { keeperHint: hint, errorText: hint });
        else this.coil.setState("failed", { errorText: hint });
      }
    } catch (err) {
      this.coil.setState("failed", { errorText: err.message });
    }
  }

  async clearPending() {
    await evo.clearHeldWish();
    this.coil.setState(this.coil.stage === "blank" ? "blank" : "resting", { pendingWishText: "" });
  }

  async maybeFlushPending() {
    if (!this.mindConnected || this.activeWishId) return;
    const pending = await evo.getHeldWish();
    if (!pending || !pending.text) return;
    await evo.clearHeldWish();
    await this.submitWish(pending.text, pending.litter || 1);
  }

  async refreshStatus() {
    try {
      const st = await evo.status();
      if (st.life) this.currentLife = st.life;
      if (st.mode) this.mode = st.mode;
      if ("saveError" in st) this.coil.setSaveError(st.saveError || "");
      if (st.coreFallbackNotice) {
        this.coil.setCoreFallbackNotice(st.coreFallbackNotice, () => void evo.ackCoreFallback());
      }
      const hadMind = this.mindConnected;
      this.mindConnected = Boolean(st.mind && st.mind.name);
      this.mindName = this.mindConnected ? st.mind.name : null;
      if (this.mindConnected && !hadMind) void this.maybeFlushPending();
      return st;
    } catch { return null; }
  }

  async _detectFresh(st) {
    if (st && typeof st.fresh === "boolean") return st.fresh;
    // Stand-in until kernel sets st.fresh: fresh only when 1 life exists and no save exists.
    try {
      const [lives, saveRes] = await Promise.all([
        evo.lives(),
        fetch("/api/save", { credentials: "same-origin", cache: "no-store" }),
      ]);
      const hasSave = saveRes.ok && saveRes.status !== 204 && (await saveRes.arrayBuffer()).byteLength > 0;
      return Array.isArray(lives) && lives.length <= 1 && !hasSave;
    } catch {
      return false;
    }
  }

  async recoverAfterBoot() {
    const st = await this.refreshStatus();
    const viewParam = new URLSearchParams(location.search).get("view") || "";
    this.isFresh = viewParam === "blank" ? true : viewParam === "first" ? false : await this._detectFresh(st);

    if (this.isFresh) {
      this.coil.setStage("blank");
      this.coil.setState("blank");
    } else {
      this.coil.lockLit();
      this.coil.setState("resting");
    }

    if (st && st.wish) {
      this.activeWishId = st.wish.id || "";
      if (st.wish.phase === "choosing" && Array.isArray(st.wish.candidates) && st.wish.candidates.length) {
        this.litter.open(this.activeWishId, st.wish.candidates);
      } else if (st.wish.phase === "asking" && st.wish.ask) {
        this.coil.setState("asking", { questionText: st.wish.ask });
      } else if (st.wish.phase === "save-held") {
        this.coil.setState("save-held", {
          errorText: st.wish.reason || st.saveError || this.coil.saveError || "",
        });
      } else if (st.wish.phase === "waiting-visible") {
        this.coil.setState("waiting-hidden");
      } else if (st.wish.phase) {
        this.coil.setState("working", { sayText: "Carrying out your wish" });
      }
    } else {
      const pending = await evo.getHeldWish();
      if (pending && pending.text) {
        if (this.mindConnected) void this.maybeFlushPending();
        else this.coil.setState("no-mind", { pendingWishText: pending.text });
      }
    }
  }
}
