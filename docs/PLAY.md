# Evolutio: game and frame guide

This document describes the structure, contracts, and safe editing points of `genome/game/` and `genome/frame/` so both people and AI minds can evolve the game cleanly.

## Layout

### `genome/game/` — what is played

Every file is a small plain ES module with a header comment stating what it owns and what is safe to change.

| File | Responsibility |
|---|---|
| `game/index.html` | Minimal page shell: full-bleed `<canvas id="field">`, quiet creature-meeting note, bundled Familjen Grotesk font, and `<script type="module" src="./main.js">`. |
| `game/main.js` | Table-of-contents coordinator: loads laws, restores saved world (or begins at first light), wires renderer, camera, input, creature note, turning points, sound, plug-in rules, and `evo.onSave`. |
| `game/laws.json` | Plain JSON laws for Vita physics, light, food, energy, reproduction, mutation, and Rheinberg filter pairs (`filter`, `blank`, `filters`). |
| `game/vita.js` | Zero-dependency ES wrapper over `../engine/vita.wasm`. Exposes `Vita.create`, `Vita.restore`, `world.step`, `world.segments` (10 floats/segment), `world.creatures`, `world.field`, `world.species`, `world.events`, `world.inspect`, `world.snapshot`, and interaction helpers. |
| `game/renderer.js` | Instanced two-pass WebGL2 Rheinberg microscope renderer. Pass 1 draws tapered organic capsules into a 3-target G-buffer with depth overlap and seamless parent-to-child tissue blending; Pass 2 applies Rheinberg illumination, anti-aliased refractive rims, travelling organelles, directional eye pupils, sunlit water oases, nutrient haze, waste tint, condenser light, and subtle event ripples. Uses `{ preserveDrawingBuffer: true }` so trial portraits capture cleanly. |
| `game/camera.js` | Smooth microscope camera: pan, zoom around cursor/pinch midpoint, follow a creature by id, first-light close-up framing, and clamping so the player is never lost outside the water. |
| `game/input.js` | Pointer, touch, wheel, pinch, and keyboard input: tap water to feed, drag slowly to pan, drag quickly (or Shift-drag) to stir, press and hold for condenser light, tap a creature to follow and meet it, `Ctrl/Cmd+E` toggles the coil. |
| `game/creature-info.js` | Turns `world.inspect(i)` and `world.species()` into the species name plus two or three plain sentences describing diet, senses, anatomy, current state, and ancestry. No numbers tables. |
| `game/turning-points.js` | Watches real `world.events()` milestones (`first_leaf`, `first_eye`, `first_predator`, `first_used_tail`, `first_shell`, `first_spike`), population crashes, and species diversity. Suggests two or three fitting wishes via `evo.suggest([...])`, rate-limited and never twice for the same event. |
| `game/sound.js` | Procedural WebAudio soundscape: silent until first gesture, never runs during `evo.trial`. Soft filtered water bed plus rate-limited pitched drops for births, deaths, new species, feeding, and first light. |
| `game/rules.js` | Automatically discovers and imports every `.js` module in `game/rules/` via `GET /api/rules` (passing `?at=<id>` during trials/litters) and runs enabled rules between simulation steps. |
| `game/rules/gentle_tide.js` | Tiny example plug-in rule, switched off (`enabled: false`). |
| `game/save.js` | Binary save envelope (`EVO1` header + JSON metadata + raw Vita snapshot) that also restores raw `VITA` snapshots seamlessly. |
| `game/palette.js` | Reads Rheinberg filter pairs from `laws.json`, computes contrast, updates CSS variables, and notifies the frame with `evo.filter({ field, specimen })`. |

### `genome/frame/` — the interface

| File | Responsibility |
|---|---|
| `frame/index.html` | Dual-layer game iframe (`#game-frame` + `#game-staging` for smooth cross-birth light transitions), coil root, screen-reader live region, lineage overlay, litter overlay, and silent off-screen trial host. |
| `frame/style.css` | Familjen Grotesk typography, Rheinberg CSS variables (`--field`, `--field-center`, `--field-edge`, `--specimen`), zero boxes/borders/shadows, 2px round-cap strokes, high-contrast `:focus-visible`, responsive narrow/200% zoom rules, and `prefers-reduced-motion`. |
| `frame/main.js` | Coordinator for SSE events, heartbeats (`/api/alive`), smooth cross-birth iframe swaps, reload state recovery (asking/litter/hidden-trial), pending no-mind wish storage and auto-dispatch once a mind connects, and keyboard shortcuts. |
| `frame/coil.js` | Fern-tip 2px SVG coil across all states: `blank`, `resting`, `stirring`, `open` (with quiet text actions: Three versions, Lineage, Sound, Slower, Faster, Minds), `working`, `asking`, `waiting-hidden`, `failed`, `limit`, and `no-mind`. |
| `frame/lineage.js` | Upward-growing tree of life drawn with the coil's 2px line, round portraits (with cell fallback when absent), wish captions, living version highlight, early-ending sibling branches, pan/zoom, and dense-tree decluttering for 1 to 200+ versions. |
| `frame/litter.js` | Three live round dishes running the same moment of the world; players can interact inside each dish, choose one, and watch it expand to fill the window while the others shrink away. |
| `frame/trial.js` | Off-screen 320x320 silent iframe host for game and frame candidate trials. |

## Frame <-> Game messages (same origin)

- Game -> Frame: `evo:filter`, `evo:suggest`, `evo:stage` (`"blank" | "dividing" | "lit"`), `evo:game-ready`, `evo:toggle-coil`.
- Frame -> Game: `evo:save-request`, `evo:first-light`, `evo:speed`, `evo:mute`, `evo:follow-clear`.

## Replacing the whole game

Any wish may replace `game/` completely (for example, turning Evolutio into a card game or rhythm game). Keep three small habits so the frame and kernel stay happy:
1. Keep `<canvas>` or visible DOM content drawing via `requestAnimationFrame` so the 3-second trial probe confirms life and captures a portrait.
2. Wire `evo.onSave(() => ...)` and `await evo.load()` so player progress carries across later wishes.
3. Call `evo.filter({ field, specimen })` with at least 4.5:1 contrast so the coil and lineage wear your game's colours.

## Adding a plug-in rule

Create a file such as `genome/game/rules/fear_of_light.js`:

```js
export default {
  name: "fear-of-light",
  every: 4,
  apply(world) {
    // inspect world.creatures or world.field("light") and call world.push(...)
  },
};
```

No other file needs to be edited; `game/rules.js` discovers and loads it automatically on boot and in trials.
