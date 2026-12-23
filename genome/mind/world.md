# Genome APIs

## Kernel bridge (`bridge/evo.js`)

Import from `/bridge/evo.js` (or `../bridge/evo.js`):

```js
import { evo } from "/bridge/evo.js";

await evo.wish(text, { litter: 1 });       // submit a wish (1 or 3); game-started wishes respect limits
const unsub = evo.on(event, fn);           // events: status, say, action, trial, litter, born, stillborn, ask, failed, returned, hand, suggest, filter, frame-space, away
const lives = await evo.lives();           // [{id, parent, wish, title, note, by, at, fate, litter?}]
await evo.goTo(lifeId);                    // return to an earlier life
await evo.save(bytesOrJson);               // one save slot per life (refused until evo.load() resolves)
const bytes = await evo.load();            // Uint8Array | null (null only when no save exists; throws on error)
const prev = await evo.load({ which: "previous" }); // prior save when latest is damaged
evo.onSave(() => world.snapshot());        // ONE handler only (registering a second throws)
evo.keep("score", { best: 12 });           // store small JSON extras inside the same save (256 KiB total)
const saved = evo.kept("score");           // read extra JSON restored with the save
evo.cannotOpen("reason");                  // lock saves and fail a trial if a saved world cannot open
for await (const chunk of evo.ask(prompt, { system })) { /* streamed text from the mind */ }
evo.suggest(["Wish one", "Wish two"]);     // invite the player with wishes that fit what just happened
evo.filter({ field: "#5B1033", specimen: "#B9F3DA" }); // tell the frame which Rheinberg colours to wear
evo.frameSpace.bottom;                     // live px reserved at bottom by coil/suggestions (CSS `--evo-frame-bottom`)
evo.away;                                  // true while the player types a wish, answers, looks at earlier versions or chooses between three, and cannot play
evo.trial;                                 // true inside off-screen trials and litter previews
```

Never call external URLs; the play origin CSP blocks outside network requests.

**One save, with extras:** There is only one save slot (`evo.onSave` accepts a single handler; adding a second is an error). Any rule, score, or mode that needs to remember state across reloads or wishes should call `evo.keep(name, value)` and `evo.kept(name)` instead of `evo.onSave`. Never create a blank world when `evo.load()` fails or a save cannot be opened: try `evo.load({ which: "previous" })`, then call `evo.cannotOpen(reason)`.

**The frame needs nothing from a game:** If you replace the whole game (for instance a card game or puzzle), the frame decides first light from the kernel, enters its resting coil on its own, always offers Lineage and Minds, and captures `Ctrl/Cmd+E` and `Escape` automatically even if the game sends no messages to the frame.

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
world.events();             // drains events since last call; inside rules use `ctx.events` instead!
```

## Where to edit for common wishes

Every file is small (< 300 lines) with a top comment explaining what it owns and what is safe to change:

- **Colours & Rheinberg filters**: `game/laws.json` (the active colour pair appears once in `"filter"`; alternates live in `"filters"`), `game/palette.js`, `game/shaders/light-pass.js`
- **Creature looks & shaders**: `game/body-geometry.js` (shapes, curves, eyes, tails), `game/shaders/body-pass.js`, `game/shaders/light-pass.js`
- **Simulation rules & behaviour**: drop a new file in `game/rules/<name>.js` (auto-loads via `GET /api/rules`, no other edit needed! Built-in `game/rules/spore_return.js` drifts in a new spore if a lit world goes empty)
- **Goals, scores & text on screen**: `game/hud.js` (`#hud` slot + creature note), `game/creature-info.js`, persist scores via `evo.keep`/`evo.kept`, keep UI clear of `var(--evo-frame-bottom, 96px)`
- **Controls, camera & possessing a creature**: `game/input.js`, `game/camera.js` (`camera.followId` is the `world.creatures.id[i]` of the currently followed creature, or `null`), plus a rule in `game/rules/` using `world.push(i, fx, fy)`
- **Sounds**: `game/sound.js` (WebAudio water bed and chimes; stays silent in `evo.trial`)
- **New visual things in the water**: `game/effects.js` + `game/shaders/fx-pass.js` (ripples, spores, trails, particles)
- **Turning points & hints**: `game/turning-points.js` (queued milestone wishes), `game/hints.js` (first-ten-minutes discovery hints)
- **Whole-game replacement (new genre)**: `game/index.html`, `game/main.js` (keep `requestAnimationFrame`, `evo.onSave` if saving, and clear `var(--evo-frame-bottom, 96px)`)
- **Frame / coil / lineage / litter**: `frame/main.js`, `frame/coil.js`, `frame/coil-templates.js`, `frame/lineage.js`, `frame/lineage-layout.js`, `frame/litter.js`, `frame/wish-flow.js`, `frame/transitions.js`, `frame/window-lock.js`, `frame/style-{base,coil,overlays}.css`

## Plug-in rules (`game/rules/*.js`)

Any `.js` file in `game/rules/` loads automatically and runs between simulation steps. The game drains `world.events()` once per step and hands the array to rules as `ctx.events` (never call `world.events()` inside a rule):

```js
export default {
  name: "fear-of-light",
  every: 4,                                // run every N ticks (set enabled: false to disable)
  apply(world, { events, hud, effects, camera }) {
    // Use `events` for births/deaths/kills/milestones; `camera.followId` for the followed creature id;
    // `evo.keep("my-rule", data)` / `evo.kept("my-rule")` to remember state across saves.
  }
};
```
