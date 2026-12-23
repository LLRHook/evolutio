# Evolutio: game and frame guide

This document records the modular structure, contracts, and safe edit points of `genome/game/` and `genome/frame/` for developers. Note that AI minds read `genome/mind/*.md` and each file's top comment (minds do not see `docs/`), so every contract here is mirrored in `genome/mind/world.md` and file headers.

## Where to edit for common wishes

| Wish topic | Files to edit |
|---|---|
| Colours & Rheinberg filters | `game/laws.json`, `game/palette.js`, `game/shaders/light-pass.js` |
| Creature looks & silhouettes | `game/body-geometry.js`, `game/shaders/body-pass.js`, `game/shaders/light-pass.js` |
| New simulation rules | Add `game/rules/<name>.js` (auto-loaded via `GET /api/rules`) |
| Goals, scores, text on screen | `game/hud.js`, `game/creature-info.js` |
| Controls & camera | `game/input.js`, `game/camera.js` |
| Sounds | `game/sound.js` |
| New visual things in the water | `game/effects.js`, `game/shaders/fx-pass.js` |
| Whole-game / genre swap | `game/index.html`, `game/main.js` |
| Frame, coil, lineage, litter | `frame/coil.js`, `frame/lineage.js`, `frame/litter.js`, `frame/style-*.css` |

## File layout

### `genome/game/`

- `index.html`: full-bleed `<canvas id="field">`, feathered optical-veil `#creature-note` and `#hud` slots, bundled Familjen Grotesk.
- `main.js`: short table-of-contents coordinator wiring all modules, adaptive speed loop, and `evo.onSave`.
- `laws.json`: Vita simulation laws and Rheinberg filter pairs (`filter`, `blank`, `filters`).
- `vita.js`: zero-dependency ES module wrapper over `../engine/vita.wasm` (10-float `world.segments`).
- `body-geometry.js`: converts `world.segments` into Hermite-curved organic capsules with soft segment swellings, tucked directional eyes, anterior mouth collars, flex-curved swimming tails, and slender spines.
- `shaders/gl-helpers.js`: small WebGL2 shader compile, link, and instanced VAO helpers.
- `shaders/body-pass.js`: Pass 1 depth-buffered G-buffer shaders.
- `shaders/light-pass.js`: Pass 2 Rheinberg illumination shaders (luminous specimen leaves/vacuoles, size-faded eye/mouth LOD, travelling organelles, radial water falloff with zero rectangular edges, sunlit oases, nutrient mist, condenser lamp).
- `shaders/fx-pass.js`: Pass 3 soft ripple & water-effect shaders.
- `effects.js`: water event ripples (births, deaths, bites, new species, feed taps) and custom water effects.
- `renderer.js`: WebGL2 pipeline coordinator and unstretched 240x240 square portrait capture.
- `camera.js`: close default lens (~70–110 px creatures, ~25–60 in view), slow autonomous drift toward lively water until the player takes control, pan/zoom/follow, dish clamping, and full-dish zoom-out.
- `input.js`: tap to feed, slow drag to pan, fast drag / Shift-drag to stir, press-and-hold condenser light, tap creature to follow, wheel/pinch zoom, keyboard pan/zoom/`Ctrl+E`.
- `hud.js`: on-screen goals/scores slot (`#hud`) and creature-meeting note display.
- `creature-info.js`: plain-language creature descriptions from real genome, senses, and ancestry.
- `hints.js`: quiet first-ten-minutes discovery hints near the coil (only after stillness, permanently retired once done, max once/minute after first light, silent in trials).
- `first-light.js`: first-light transition controller and life-locked portrait uploader (`PUT /api/portrait?life=<id>`).
- `turning-points.js`: queued, non-repeating milestone wish suggestions driven by real simulation events.
- `sound.js`: procedural WebAudio water bed and pitched drops (off until gesture, mute persisted across births/restarts, disabled during `evo.trial`).
- `rules.js`, `rules/spore_return.js` & `rules/gentle_tide.js`: guarded auto-loader for `game/rules/*.js` (pauses a throwing rule, tells the player, and offers a wish to mend it; hands per-step `events` to rules), the default life-never-ends-for-good spore arrival rule, plus one switched-off example.
- `save.js`: `EVO1` metadata + Vita binary snapshot envelope with `evo.keep`/`evo.kept` extras, previous-save fallback, cannot-open stop screen, strict `laws.json` parsing, and random first seed.
- `palette.js`: Rheinberg filter lookup (primary filter once in `laws.json`'s `filter`, alternates in `filters`), contrast helpers, and `evo.filter` sync.

### `genome/frame/`

- `index.html`: dual-iframe stage (`#game-frame` + `#game-staging`), coil, live region, lineage, litter, silent trial host.
- `style-base.css`, `style-coil.css`, `style-overlays.css`: focused stylesheets using Familjen Grotesk, Rheinberg CSS variables, feathered high-contrast optical veils (`>= 4.5:1`), constant `>= 14px` lineage labels, wrapping wish textarea, narrow-screen layouts, and `prefers-reduced-motion`.
- `main.js`: short table-of-contents coordinator wiring stage, coil, lineage, litter, trials, wish flow, heartbeats, and shortcuts.
- `window-lock.js`: Web Locks + BroadcastChannel single-active-window guard with smooth takeover overlay.
- `transitions.js`: queued dual-iframe cross-birth swap, WCAG >= 4.5:1 contrast-guarded filter sync, and capture-phase `Ctrl/Cmd+E` & `Escape` forwarding for any game.
- `wish-flow.js`: wish submission, kernel `/api/held-wish` persistence, `save-held` birth resolution, kernel `fresh` first-light check, SSE event routing, and reload recovery.
- `coil.js` & `coil-templates.js`: 2px fern-tip coil across all 10 states with auto-growing wrapping `<textarea id="wish-input">`, compact bottom suggestion strip, and live `evo.frameSpace.bottom` / `--evo-frame-bottom` clearance published to the game iframe.
- `lineage-layout.js` & `lineage.js`: upward-growing tree of life with constant `>= 14px` screen-space labels, importance-based collision hiding, real round portraits, pan/zoom, and resize refit.
- `litter.js`: three live round touchable dishes (row on desktop, 2-over-1 triangle on narrow screens) with expand-on-choose and reload recovery.
- `trial.js`: silent off-screen 320x320 trial iframe host.
