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
world.segments;                            // Float32Array, stride 8: x, y, radius, angle, kind, hue, energy, creatureIndex
world.creatures;                           // typed views: id, species, x, y, vx, vy, energy, age, generation, firstSegment, count
world.field(name);                         // { data: Float32Array, width, height } for "light", "nutrient", "waste"
world.species();                           // [{ id, name, parent, population, firstSeen, traits }]

// Direct interaction with the water and creatures:
world.spawn(genome, x, y);
world.kill(i);
world.push(i, fx, fy);
world.feed(x, y, amount);
world.stir(x, y, dx, dy);
world.pick(x, y);                          // creature index at (x, y), or -1
world.inspect(i);                          // readable genome, segments and current senses

// Persistence and events:
const bytes = world.snapshot();            // versioned Uint8Array snapshot
const restored = await Vita.restore(bytes, laws);
world.events();                            // births, deaths, kills, new species since last call
```

## Plug-in rules (`game/rules/*.js`)

Rules run between simulation steps. Each module exports:

```js
export default {
  name: "fear-of-light",
  every: 4,                                // run every N ticks
  apply(world) { /* inspect fields/creatures and apply pushes, feeding, or laws */ }
};
```
