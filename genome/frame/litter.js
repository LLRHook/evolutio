// The litter: three round live dishes running the same moment of the same world.
// Players watch and touch each dish, choose one, and watch it open to fill the window
// while the others shrink softly away.
// Safe to change: dish layout, wording, or expand animation timing.

export class LitterView {
  constructor(overlayEl, { onChoose, onStop }) {
    this.el = overlayEl;
    this.onChoose = onChoose;
    this.onStop = onStop;
    this.isOpen = false;
    this.choosing = false;
    this.wishId = "";
    this.candidates = [];
  }

  open(wishId, candidates) {
    this.wishId = wishId || "";
    this.candidates = Array.isArray(candidates) ? candidates : [];
    this.choosing = false;
    this.isOpen = true;
    this.el.hidden = false;

    const dishHtml = this.candidates
      .map(
        (cand, idx) => `
          <div class="litter-dish" data-cand-id="${escapeAttr(cand.id)}">
            <div class="litter-lens">
              <iframe src="${escapeAttr(cand.url)}" title="${escapeAttr(cand.title || `Version ${idx + 1}`)}"></iframe>
            </div>
            <p class="litter-dish-title">${escapeHtml(cand.title || `Version ${idx + 1}`)}</p>
            ${cand.note ? `<p class="litter-dish-note">${escapeHtml(cand.note)}</p>` : ""}
            <button type="button" class="litter-choose-btn" data-choose-id="${escapeAttr(cand.id)}">Choose this one</button>
          </div>
        `,
      )
      .join("");

    this.el.innerHTML = `
      <h2 class="litter-heading">Three versions grew from your wish. Choose the one to keep.</h2>
      <div class="litter-dishes">${dishHtml}</div>
      <div class="coil-actions">
        <button type="button" class="quiet-btn" id="litter-cancel">Keep current version</button>
      </div>
    `;

    this.el.querySelectorAll("[data-choose-id]").forEach((btn) => {
      btn.addEventListener("click", () => {
        if (this.choosing) return;
        this.choosing = true;
        const chosenId = btn.dataset.chooseId;
        this._animateChoice(chosenId);
      });
    });

    this.el.querySelector("#litter-cancel")?.addEventListener("click", () => {
      if (this.choosing) return;
      this.close();
      this.onStop();
    });

    requestAnimationFrame(() => {
      this.el.classList.add("open");
      this.el.querySelector("[data-choose-id]")?.focus();
    });
  }

  _animateChoice(chosenId) {
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    this.el.querySelectorAll(".litter-dish").forEach((dish) => {
      if (dish.dataset.candId === chosenId) {
        dish.classList.add("chosen");
      } else {
        dish.classList.add("unselected");
      }
    });
    const delay = reduced ? 90 : 340;
    setTimeout(() => {
      void this.onChoose(this.wishId, chosenId);
    }, delay);
  }

  close() {
    this.isOpen = false;
    this.choosing = false;
    this.el.classList.remove("open");
    setTimeout(() => {
      if (!this.isOpen) {
        this.el.hidden = true;
        this.el.innerHTML = "";
      }
    }, 260);
  }
}

function escapeHtml(str) {
  return String(str || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function escapeAttr(str) {
  return escapeHtml(str).replace(/'/g, "&#39;");
}
