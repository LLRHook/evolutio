# Genome APIs

## Kernel bridge (`bridge/evo.js`)

Import from `/bridge/evo.js` (or `../bridge/evo.js`):

```js
import { evo } from "/bridge/evo.js";

await evo.wish(text, { litter: 1 });       // submit a wish (1 or 3); game-started wishes respect limits
const unsub = evo.on(event, fn);           // events: status, say, action, trial, litter, born, stillborn, ask, failed, returned, hand, suggest, filter
const lives = await evo.lives();           // [{id, parent, wish, title, note, by, at, fate, litter?}]
await evo.goTo(lifeId);                    // return to an earlier life
await evo.save(bytesOrJson);               // save current world (Uint8Array, ArrayBuffer, string, or JSON)
const bytes = await evo.load();            // Uint8Array | null (latest save from current life or nearest ancestor)
evo.onSave(() => world.snapshot());        // called before a birth so the new version inherits the living world
for await (const chunk of evo.ask(prompt, { system })) { /* streamed text from the mind */ }
evo.suggest(["Wish one", "Wish two"]);     // invite the player with wishes that fit what just happened
evo.filter({ field: "#5B1033", specimen: "#B9F3DA" }); // tell the frame which Rheinberg colours to wear
evo.frameSpace.bottom;                     // live px reserved at the bottom by the coil & suggestions (also CSS var `--evo-frame-bottom`)
evo.trial;                                 // true while running inside the off-screen trial probe
```

Never call external URLs; the play origin CSP blocks outside network requests.

## Living simulation (`game/vita.js` + `engine/vita.wasm`)

```js
const world = await Vita.create({ seed, laws });
world.step(n);                             // advance simulation by n ticks
world.time;                                // elapsed simulation ticks
world.laws(patch);                         // hot-update numeric laws

world.segments;                            // Float32Array, stride 10: x, y, radius, angle, kind, hue, energy, creatureIndex, parent, flex
world.creatures;                           // typed views: count, id, species, x, y, vx, vy, energy, age, generation, firstSegment, segmentCount
world.field(name);                         // { data: Float32Array, width, height } for "light", "nutrient", "waste", "flowX", "flowY"
world.species();                           // [{ id, name, parent, population, firstSeen, traits }]

world.spawn(genome, x, y);  world.kill(i);  world.push(i, fx, fy);
world.feed(x, y, amount);   world.stir(x, y, dx, dy);
world.pick(x, y);           world.inspect(i);
world.snapshot();           await Vita.restore(bytes, laws);
world.events();             // births, deaths, kills, new_species, extinct, milestone
```

## Where to edit for common wishes

Every file is small (< 300 lines) with a top comment explaining what it owns and what is safe to change:

- **Colours & Rheinberg filters**: `game/laws.json` (`filter`, `filters`), `game/palette.js`, `game/shaders/light-pass.js`
- **Creature looks & shaders**: `game/body-geometry.js` (shapes, curves, eyes, tails), `game/shaders/body-pass.js`, `game/shaders/light-pass.js`
- **Simulation rules & behaviour**: drop a new file in `game/rules/<name>.js` (auto-loads via `GET /api/rules`, no other edit needed! Built-in `game/rules/spore_return.js` drifts in a new spore if a lit world goes empty; set `enabled: false` if a player wishes extinction to stay final)
- **Goals, scores & text on screen**: `game/hud.js` (`#hud` slot + creature meeting note), `game/creature-info.js`; keep bottom-positioned UI clear of `var(--evo-frame-bottom, 96px)`
- **Controls, camera & possessing a creature**: `game/input.js` (tap, drag, stir, hold light, keys), `game/camera.js` (zoom, follow, drift), plus a rule in `game/rules/` using `world.push(idx, fx, fy)`
- **Sounds**: `game/sound.js` (WebAudio water bed and event chimes; stays silent in `evo.trial`)
- **New visual things in the water**: `game/effects.js` + `game/shaders/fx-pass.js` (ripples, spores, trails, particles)
- **Turning-point invitations**: `game/turning-points.js`
- **Whole-game replacement (new genre)**: `game/index.html`, `game/main.js` (keep `requestAnimationFrame`, `evo.onSave`, `evo.filter`, and clear `var(--evo-frame-bottom, 96px)`)
- **Frame / coil / lineage / litter**: `frame/main.js`, `frame/coil.js`, `frame/coil-templates.js`, `frame/lineage.js`, `frame/lineage-layout.js`, `frame/litter.js`, `frame/wish-flow.js`, `frame/transitions.js`, `frame/style-base.css`, `frame/style-coil.css`, `frame/style-overlays.css`

## Plug-in rules (`game/rules/*.js`)

Any `.js` file in `game/rules/` loads automatically and runs between simulation steps:

```js
export default {
  name: "fear-of-light",
  every: 4,                                // run every N ticks (set enabled: false to disable)
  apply(world, { hud, effects }) { /* inspect fields/creatures, push/feed, update hud or add effects */ }
};
```
