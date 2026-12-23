// HTML templates and SVG path builders for the fern-tip coil interface.
// Safe to change: wording, placeholder copy, or coil line proportions.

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

export function escapeHtml(str) {
  return String(str || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

export function inputRowHtml(width, { ariaLabel, placeholder }) {
  return `
    <form class="coil-form" id="coil-form">
      <div class="coil-input-row">
        <textarea id="wish-input" class="coil-input" rows="1" autocomplete="off" aria-label="${escapeHtml(ariaLabel)}" placeholder="${escapeHtml(placeholder)}"></textarea>
        <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
          <path class="coil-path" d="${buildCoilPath(width - 20, 36, 18, 2, "L0 54")}"/>
        </svg>
        <button type="submit" class="coil-spiral-btn" id="wish-submit" aria-label="Send"></button>
      </div>
    </form>
  `;
}

export function partialCoilHtml(width, statusText, actionsHtml) {
  const half = Math.min(180, width * 0.34);
  const cx = width * 0.5 + half * 0.45;
  const tailX = width * 0.5 - half * 0.55;
  return `
    <div class="coil-scrim" data-has-text="true">
      <p class="coil-status" id="say-line">${escapeHtml(statusText)}</p>
      <div class="coil-line-wrap">
        <svg class="coil-svg" viewBox="0 0 ${width} 58" aria-hidden="true">
          <path class="coil-path" d="${buildCoilPath(cx, 36, 18, 2, `L${tailX.toFixed(1)} 54`)}"/>
        </svg>
      </div>
      <div class="coil-actions">${actionsHtml}</div>
    </div>
  `;
}

export function blankCoilHtml(width) {
  return `
    <div class="coil-scrim" data-has-text="true">
      <p class="coil-prompt">This is alive. What should it become?</p>
      ${inputRowHtml(width, { ariaLabel: "Your wish", placeholder: "" })}
      <div class="coil-actions" role="toolbar" aria-label="World actions">
        <button type="button" class="quiet-btn" id="action-lineage">Lineage</button>
        <button type="button" class="quiet-btn" id="action-minds">Minds</button>
      </div>
    </div>
  `;
}

export function restingCoilHtml() {
  return `
    <div class="coil-scrim" data-has-text="false">
      <button type="button" class="coil-hit" id="coil-open-btn" aria-label="Open wish line" aria-expanded="false">
        <svg class="coil-svg" viewBox="0 0 64 58" aria-hidden="true">
          <path class="coil-path" d="${buildCoilPath(32, 34, 18, 2.6)}"/>
        </svg>
      </button>
    </div>
  `;
}

export function stirringCoilHtml(suggestions) {
  const items = (suggestions || [])
    .slice(0, 3)
    .map((w, idx) => `<button type="button" class="coil-suggestion-btn" data-suggest-idx="${idx}">${escapeHtml(w)}</button>`)
    .join("");
  return `
    <div class="coil-scrim" data-has-text="true">
      <div class="coil-suggestions" role="group" aria-label="Suggested wishes">${items}</div>
      <div class="coil-stir-bar">
        <button type="button" class="coil-hit stirring" id="coil-open-btn" aria-label="Open wish line" aria-expanded="false">
          <svg class="coil-svg" viewBox="0 0 64 58" aria-hidden="true">
            <path class="coil-path" d="${buildCoilPath(32, 34, 18, 2.4)}"/>
          </svg>
        </button>
        <button type="button" class="quiet-btn" id="action-dismiss">Not now</button>
      </div>
    </div>
  `;
}

export function openCoilHtml(width, { muted, litterMode }) {
  const soundText = muted ? "Sound off" : "Sound on";
  const threePressed = litterMode === 3 ? "true" : "false";
  return `
    <div class="coil-scrim" data-has-text="true">
      ${inputRowHtml(width, {
        ariaLabel: "Your wish",
        placeholder: litterMode === 3 ? "Ask for three versions" : "What should this become?",
      })}
      <div class="coil-actions" role="toolbar" aria-label="World actions">
        <button type="button" class="quiet-btn" id="action-litter" aria-pressed="${threePressed}">Three versions</button>
        <button type="button" class="quiet-btn" id="action-lineage">Lineage</button>
        <button type="button" class="quiet-btn" id="action-sound" aria-pressed="${muted ? "true" : "false"}">${soundText}</button>
        <button type="button" class="quiet-btn" id="action-slower">Slower</button>
        <button type="button" class="quiet-btn" id="action-faster">Faster</button>
        <button type="button" class="quiet-btn" id="action-minds">Minds</button>
      </div>
    </div>
  `;
}
