# Vita: the living simulation

Vita (`core/vita/`) is Evolutio's pure-Rust, deterministic, 2D soft-bodied evolution simulation. It builds natively for tests and headless observation, and to `wasm32-unknown-unknown` with raw C-ABI exports (no `wasm-bindgen`) wrapped by [vita.js](../genome/game/vita.js).

## How life works

- **Water & fields:** A 2D dish with three diffusing scalar fields (`light`, `nutrient`, `waste`) and a stirred fluid velocity field (`flowX`, `flowY`). Sunlight forms gently drifting bright oases; photosynthetic biomass self-shades local light, naturally bounding carrying capacity without a scripted fitness function.
- **Soft bodies:** Each creature grows from a **body genome** (a tree of round segments with optional bilateral symmetry `mirror`, non-chiral radial symmetry `radial` (`3, 5, 6, 7, 8` — never 4, with alternating or zero arm bend and opposing muscle phase), serial repetition with taper and curvature (`repeat` `1..8`, `scale`, `bend`), trunk-repeated limbs (`repeat_on`), rest angles, spacing, stiffness, and muscle channels). Momentum-conserving position constraints keep parent-child bond lengths tightly bounded even in high-speed collisions. There are eight segment kinds:
  - `body` (0): structural core with modest baseline photosynthesis (`body_leaf_factor`), allowing the 1-segment founding cell to survive and divide.
  - `leaf` (1): specialized photosynthetic frond harvesting energy from local shaded light and trace nutrients.
  - `mouth` (2): feeds on dissolved nutrient detritus and bites flesh from other creatures on contact.
  - `spike` (3): deals kinetic and contact damage to non-kin creatures, spilling part of their energy as detritus.
  - `tail` (4): slender flexible propulsion fin with high anisotropic drag (`anisotropy`) and passive hydrodynamic pitch (`fin_flex`); swimming emerges strictly from pushing against water.
  - `eye` (5): directional vision cone reporting nearby prey, relative angle, and threats to the brain.
  - `shell` (6): armored segment reducing incoming mouth and spike damage.
  - `store` (7): low-upkeep energy vacuole multiplying storage capacity (`store_capacity`).
- **Recurrent brains:** Each creature carries a small leaky `tanh` recurrent neural network (`2..10` hidden neurons) mapping 14 normalized senses (bias, light and its forward/side gradients, nutrient and its forward/side gradients, own energy fraction, touch, forward speed, eye prey/angle/threat, waste) to 4 muscle channels. Recurrent loops allow central pattern generators (swimming oscillations) and sensorimotor reflexes to evolve without any "move forward" primitive.
- **Thermodynamics & economy:** Light is the primary energy input. Upkeep scales with segment area, kind, gentle Kleiber-like allometry (letting fast small swimmers and slow large bodies coexist across 5:1+ size spans), brain size, muscle effort, local waste toxicity, and size-scaled senescence after `max_age`. Dead bodies return energy to the `nutrient` field (`corpse_return`) at dissipative efficiency.
- **Species & events:** Offspring whose genetic distance from their parent species founder exceeds `species_threshold` found a new cladistic species with a stable, deterministic, pronounceable name and ancestry link.

## Laws (`genome/game/laws.json`)

Every law below can be set in `genome/game/laws.json` or patched live via `world.laws(patch)`. Missing keys fall back to defaults, unknown keys (such as `filter`, `blank`, and `filters` Rheinberg pairs for the frame) are ignored cleanly, and non-finite or out-of-range values are clamped.

### World & physics

| Law | Range | Description |
|---|---|---|
| `world_width` | `320..4000` | Dish width in simulation units. |
| `world_height` | `240..3000` | Dish height in simulation units. |
| `dt` | `0.05..0.5` | Integration time step per simulation tick. |
| `water_drag` | `0.005..0.8` | Baseline fluid drag coefficient of the water. |
| `anisotropy` | `1.0..16.0` | Perpendicular-to-parallel drag ratio for `tail` fins (enables swimming thrust). |
| `body_anisotropy` | `1.0..6.0` | Drag anisotropy ratio for non-tail segments. |
| `joint_stiffness` | `0.05..1.2` | Spring stiffness holding bonded body segments at their rest spacing. |
| `joint_damping` | `0.02..0.9` | Velocity damping on inter-segment joints. |
| `muscle_strength` | `0.0..5.0` | Torque multiplier applied by brain motor signals to segment joints. |
| `fin_flex` | `0.0..1.5` | Hydrodynamic weathervane compliance of `tail` fins during lateral sweeps. |
| `collision_push` | `0.0..1.5` | Soft-body elastic repulsion strength between overlapping creatures. |
| `wall_margin` | `8.0..120.0` | Distance from dish walls where soft inward boundary cushion begins. |
| `flow_decay` | `0.8..0.999` | Per-step retention factor for player-stirred water currents. |
| `temperature` | `0.2..2.5` | Global rate multiplier for metabolism, photosynthesis, diffusion, and thermal jitter. |

### Fields (light, nutrient, waste)

| Law | Range | Description |
|---|---|---|
| `light_intensity` | `0.0..4.0` | Overall brightness of the illuminated microscope field. |
| `light_contrast` | `0.0..1.0` | Contrast between bright drifting sunlit oases and dimmer surrounding water. |
| `light_drift` | `0.0..0.01` | Angular drift speed of the sunlit oases across the dish. |
| `light_shade` | `0.0..0.08` | Self-shading coefficient per unit photosynthetic area in a grid cell. |
| `nutrient_initial` | `0.0..3.0` | Initial dissolved nutrient concentration across the dish at world creation. |
| `nutrient_inflow` | `0.0..0.02` | Slow background mineral nutrient trickle added per grid cell per step. |
| `nutrient_diffusion` | `0.0..0.24` | Spatial diffusion rate of dissolved nutrient detritus on the grid. |
| `nutrient_decay` | `0.0..0.05` | Fractional decay rate of excess free nutrient per step. |
| `waste_diffusion` | `0.0..0.24` | Spatial diffusion rate of metabolic waste on the grid. |
| `waste_to_nutrient` | `0.0..0.1` | Rate at which metabolic waste decomposes back into mineral nutrient. |
| `waste_toxicity` | `0.0..3.0` | Multiplier increasing metabolic upkeep in high-waste crowded water. |
| `corpse_return` | `0.0..1.0` | Fraction of a dead creature's biomass and remaining energy returned as nutrient. |

### Energy economy & segments

| Law | Range | Description |
|---|---|---|
| `leaf_rate` | `0.0..0.5` | Energy harvested per step per unit `leaf` area at unit effective light. |
| `body_leaf_factor` | `0.0..1.0` | Fraction of `leaf_rate` harvested by plain `body` segments (sustains the first cell). |
| `leaf_nutrient_uptake` | `0.0..1.0` | Fraction of photosynthetic yield drawn from local dissolved nutrient minerals. |
| `mouth_detritus_rate` | `0.0..1.5` | Rate at which a `mouth` segment consumes dissolved nutrient detritus. |
| `mouth_bite_rate` | `0.0..4.0` | Energy drained per step when a `mouth` segment bites another creature. |
| `predation_efficiency` | `0.0..1.0` | Fraction of bitten prey energy absorbed by the predator. |
| `spike_damage` | `0.0..8.0` | Damage multiplier dealt when a `spike` segment strikes a non-kin creature. |
| `spike_spill` | `0.0..1.0` | Fraction of spike-dealt damage spilled into the local `nutrient` field. |
| `shell_armor` | `0.0..0.95` | Fractional damage reduction provided by `shell` segments against bites and spikes. |
| `eye_range` | `20.0..400.0` | Vision cone range in world units for a baseline `eye` segment. |
| `store_capacity` | `1.0..8.0` | Energy storage capacity multiplier for `store` segments relative to normal segments. |
| `base_upkeep` | `0.0005..0.2` | Baseline metabolic upkeep cost per unit segment area per step. |
| `muscle_cost` | `0.0..0.05` | Energy cost multiplier for active muscle torque exertion. |
| `brain_cost` | `0.0..0.02` | Metabolic upkeep cost per hidden brain neuron per step. |
| `growth_rate` | `0.0002..0.05` | Juvenile growth increment per step from newborn scale to full adult size. |
| `max_age` | `500..200000` | Age in steps after which senescence progressively raises metabolic upkeep. |

### Reproduction, mutation & species

| Law | Range | Description |
|---|---|---|
| `repro_cost_factor` | `0.3..4.0` | Multiplier on body-mass energy threshold required before dividing. |
| `repro_cooldown` | `20..4000` | Minimum steps between successive divisions of the same parent. |
| `mutation_rate` | `0.0..1.0` | Probability scale of continuous parameter and brain-weight mutations per birth. |
| `structural_mutation_rate` | `0.0..1.0` | Probability of adding, removing, or changing body segments or brain neurons per birth. |
| `max_segments` | `1..48` | Maximum developed body segments allowed per creature. |
| `max_creatures` | `10..4000` | Hard safety-net population ceiling above the natural economic carrying capacity. |
| `species_threshold` | `0.2..6.0` | Genetic distance required from a clade founder to establish a new species. |

## Page wrapper (`genome/game/vita.js`)

```js
import { Vita } from "./vita.js";

const world = await Vita.create({ seed: 1, laws });
world.step(1);
world.time;                    // current simulation step
world.laws(patch);             // read or patch laws live; returns clamped object
world.segments;                // Float32Array: [x, y, radius, angle, kind, hue, energy, creatureIndex, parent, flex] * N
                               // parent = parent segment index in this same view (-1 for root), flex = muscle now (-1..1)
world.creatures;               // { count, id, species, x, y, vx, vy, energy, age, generation, firstSegment, segmentCount }
world.field("light");          // { data: Float32Array, width, height } ("light"|"nutrient"|"waste"|"flowX"|"flowY")
world.species();               // [{ id, name, parent, population, firstSeen, traits }]
world.events();                // drains births, deaths, kills, new_species, extinct, milestone events
world.spawn(genome, x, y);     // returns creature index or -1
world.kill(i);                 // removes creature i and returns biomass to nutrient
world.push(i, fx, fy);         // applies impulse to creature i
world.feed(x, y, amount);      // deposits nutrient detritus at (x, y)
world.stir(x, y, dx, dy);      // stirs water flow around (x, y)
world.pick(x, y);              // returns creature index at (x, y), or -1
world.inspect(i);              // readable genome, senses, and motor outputs, or null
const bytes = world.snapshot();// versioned binary Uint8Array with CRC-32 footer
const copy = await Vita.restore(bytes, lawsOverride);
world.destroy();               // releases WASM world handle
```

All typed-array views (`world.segments`, `world.creatures.*`, `world.field(name).data`) automatically detect WebAssembly `memory.buffer` growth and refresh without detaching errors.

## Snapshots & determinism

- **Snapshot format:** Magic `VITA` + little-endian `u32` version (`2`; v1 snapshots remain readable) + complete simulation state (seed, step, Xoshiro256++ RNG state, clamped laws JSON, fields, milestones, species table, creatures, exact positions/velocities/flex/brain states) + IEEE CRC-32 footer. Truncated, corrupted, or hostile snapshots return error handle `0` without trapping WebAssembly.
- **Bit-exact determinism:** Vita uses pure IEEE-754 `f32` arithmetic with custom polynomial `sin`/`cos`/`atan2`/`tanh` and `Xoshiro256++` (no platform `libm` transcendentals, no `HashMap` iteration). Native x86_64 and `wasm32` agree bit for bit for the same seed and laws.

## Headless tools

```bash
# Compact evolutionary history, trait shifts, and notable firsts
cargo run -p vita --release --example observe -- --seed 1 --steps 200000

# Controls: neutral reproduction (no selection) or zero mutation
cargo run -p vita --release --example observe -- --seed 1 --steps 200000 --control neutral
cargo run -p vita --release --example observe -- --seed 1 --steps 200000 --control no-mutation

# Render an SVG contact sheet of living evolved creatures
cargo run -p vita --release --example contact_sheet -- --seed 1 --steps 200000 --out sheet.svg
```
