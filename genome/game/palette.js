// Keep the colour helpers available to existing worlds.
import { evo } from "/bridge/evo.js";
export * from "./colors.js";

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
