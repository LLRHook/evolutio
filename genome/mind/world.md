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
evo.trial;                                 // true while running inside the off-screen trial probe
```

Never call external URLs; the play origin CSP blocks outside network requests.

## Living simulation (`game/vita.js` + `engine/vita.wasm`)

When the genome uses the built-in Rust/Wasm simulation (`game/vita.js`):

```js
const world = await Vita.create({ seed, laws });
world.step(n);                             // advance simulation by n ticks
world.time;                                // elapsed simulation ticks
world.laws(patch);                         // hot-update numeric laws

// Zero-copy typed array views into Wasm memory:
world.segments;                            // Float32Array, stride 10: x, y, radius, angle, kind, hue, energy, creatureIndex, parent, flex
world.creatures;                           // typed views: count, id, species, x, y, vx, vy, energy, age, generation, firstSegment, segmentCount
world.field(name);                         // { data: Float32Array, width, height } for "light", "nutrient", "waste", "flowX", "flowY"
world.species();                           // [{ id, name, parent, population, firstSeen, traits }]

// Direct interaction with the water and creatures:
world.spawn(genome, x, y);
world.kill(i);
world.push(i, fx, fy);
world.feed(x, y, amount);
world.stir(x, y, dx, dy);
world.pick(x, y);                          // creature index at (x, y), or -1
world.inspect(i);                          // readable genome, segments, senses and motor outputs

// Persistence and events:
const bytes = world.snapshot();            // versioned Uint8Array snapshot
const restored = await Vita.restore(bytes, laws);
world.events();                            // births, deaths, kills, new_species, extinct, milestone since last call
```

## Game & frame file map

- `game/main.js` — table of contents connecting `renderer.js`, `camera.js`, `input.js`, `creature-info.js`, `turning-points.js`, `sound.js`, `rules.js`, `save.js`, `palette.js`, `laws.json`, `vita.js`.
- `frame/main.js` — connects `coil.js`, `lineage.js`, `litter.js`, `trial.js`, `style.css`.
- Each file starts with a short header comment explaining what it owns and what is safe to change.

## Plug-in rules (`game/rules/*.js`)

Any `.js` file in `game/rules/` loads automatically via `GET /api/rules` and runs between simulation steps:

```js
export default {
  name: "fear-of-light",
  every: 4,                                // run every N ticks (set enabled: false to disable)
  apply(world) { /* inspect fields/creatures and apply pushes, feeding, or laws */ }
};
```
