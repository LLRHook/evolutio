// Build with cargo xtask skies, then run node tests/browser/check_skies.mjs.
// This checks the exact modules and engine in the standalone file.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const page = readFileSync(new URL("../../dist/two-skies.html", import.meta.url), "utf8");
function content(selector) {
  const start = page.indexOf(selector);
  assert.notEqual(start, -1);
  return page.slice(start + selector.length, page.indexOf("</script>", start));
}
function embedded(id) {
  return Buffer.from(content('id="' + id + '">'), "base64");
}

const map = JSON.parse(content('<script type="importmap">')).imports;
const { Vita } = await import(map["game/vita.js"]);
// Node does not resolve browser import maps, so point the single import at its data URL.
const source = Buffer.from(map["game/pair.js"].split(",")[1], "base64").toString();
const local = source.replace('"game/vita.js"', JSON.stringify(map["game/vita.js"]));
const { TwoSkies, duration } = await import("data:text/javascript;base64," + Buffer.from(local).toString("base64"));
const { instance: wasm } = await WebAssembly.instantiate(embedded("engine"));
const laws = JSON.parse(embedded("laws"));
const samples = [0, 1, 119, 120, 121, 287, 700, duration - 1, duration];
let comparisons = 0;

for (const seed of [43, 7, 77, 404, 88]) {
  const pair = await TwoSkies.start(wasm, laws, seed, 1);
  for (const strength of [1, 1.22, 0.78, 1]) {
    pair.setLight(strength);
    const references = [];
    for (const power of [1, strength]) {
      const w = await Vita.create({ seed, laws, wasm });
      w.step(1200);
      w.laws({ light_intensity: laws.light_intensity * power });
      const snapshots = new Map();
      for (const tick of samples) {
        w.step(tick + 1200 - w.time);
        snapshots.set(tick, w.snapshot());
      }
      references.push(snapshots);
      w.destroy();
    }

    for (const tick of [duration, ...samples.toReversed(), ...samples]) {
      const both = await pair.at(tick);
      for (const [i, world] of both.entries()) {
        assert.equal(world.time, tick + 1200);
        assert.equal(Buffer.compare(world.snapshot(), references[i].get(tick)), 0,
          "World changed after seeking to " + tick + " in pair " + seed);
        comparisons++;
      }
    }
  }
  for (const step of [-1, 1.5, duration + 1, NaN]) await assert.rejects(pair.at(step), RangeError);
  pair.close();
}

console.log(comparisons, "world positions matched uninterrupted play byte for byte.");
