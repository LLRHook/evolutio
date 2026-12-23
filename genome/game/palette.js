// Rheinberg illumination filter palette helpers.
// Safe to change: add new filter pairs in laws.json or adjust how specimen and field colours blend.

import { evo } from "/bridge/evo.js";

export const DEFAULT_BLANK = {
  field: "#E6EBEA",
  fieldCenter: "#F1F5F4",
  fieldEdge: "#D9E2E0",
  specimen: "#17302F",
};

export const DEFAULT_FILTER = {
  name: "wine",
  field: "#5B1033",
  fieldCenter: "#6E1640",
  fieldEdge: "#3C0820",
  specimen: "#B9F3DA",
};

export function hexToRgb(hex) {
  const clean = String(hex || "").replace(/^#/, "").trim();
  if (clean.length !== 6) return [0.36, 0.06, 0.2];
  return [
    parseInt(clean.slice(0, 2), 16) / 255,
    parseInt(clean.slice(2, 4), 16) / 255,
    parseInt(clean.slice(4, 6), 16) / 255,
  ];
}

export function relativeLuminance(hex) {
  const [r, g, b] = hexToRgb(hex).map((v) =>
    v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4),
  );
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function contrastRatio(hexA, hexB) {
  const a = relativeLuminance(hexA);
  const b = relativeLuminance(hexB);
  const hi = Math.max(a, b);
  const lo = Math.min(a, b);
  return (hi + 0.05) / (lo + 0.05);
}

export function resolveBlank(laws) {
  const raw = (laws && laws.blank) || {};
  return {
    field: raw.field || DEFAULT_BLANK.field,
    fieldCenter: raw.fieldCenter || DEFAULT_BLANK.fieldCenter,
    fieldEdge: raw.fieldEdge || DEFAULT_BLANK.fieldEdge,
    specimen: raw.specimen || DEFAULT_BLANK.specimen,
  };
}

export function resolveFilter(laws, filterName = "") {
  const list = Array.isArray(laws && laws.filters) ? laws.filters : [];
  let chosen = (laws && laws.filter) || DEFAULT_FILTER;
  if (filterName) {
    const target = String(filterName).toLowerCase();
    if (chosen && String(chosen.name || "").toLowerCase() === target) {
      // Matches the primary filter in laws.filter.
    } else {
      const match = list.find((f) => f && String(f.name || "").toLowerCase() === target);
      if (match) chosen = match;
    }
  }
  return {
    name: chosen.name || "wine",
    field: chosen.field || DEFAULT_FILTER.field,
    fieldCenter: chosen.fieldCenter || chosen.field || DEFAULT_FILTER.fieldCenter,
    fieldEdge: chosen.fieldEdge || chosen.field || DEFAULT_FILTER.fieldEdge,
    specimen: chosen.specimen || DEFAULT_FILTER.specimen,
  };
}

export function applyPaletteToDocument(pair, isBlank = false) {
  const root = document.documentElement.style;
  root.setProperty("--field", pair.field);
  root.setProperty("--field-center", pair.fieldCenter || pair.field);
  root.setProperty("--field-edge", pair.fieldEdge || pair.field);
  root.setProperty("--specimen", pair.specimen);
  document.documentElement.dataset.stage = isBlank ? "blank" : "lit";
  // Do not overwrite the parent frame's palette when running inside a litter dish preview.
  const inLitterDish = Boolean(
    window.frameElement &&
      window.frameElement.closest &&
      window.frameElement.closest("#litter-overlay"),
  );
  if (!evo.trial && !inLitterDish) {
    evo.filter({
      field: pair.field,
      specimen: pair.specimen,
    });
  }
}
