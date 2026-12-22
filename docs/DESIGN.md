# Evolutio: design

*Evolutio* is Latin for "an unrolling", the opening of a scroll. The word later came to mean evolution. This game is both.

## The idea

Evolutio is a game about evolution that itself evolves. Two kinds of selection run at once:

1. **Life evolves by itself.** A real simulation, written in Rust, grows creatures from genomes. They eat, move, breed, mutate and die. Nobody scripts what they become.
2. **The game evolves by words.** The player says what they want ("make it a deep sea horror", "I want to race them", "give them a language"). An AI the player supplies rewrites the game while it is running. It can change laws, creatures, look, sound, controls, goals and genre, the interface, the way the AI thinks, and the Rust core.

The player is the environment. Their wishes are the selection pressure on the game.

It begins almost blank: one living cell in an empty field, and a question. After a month, no two players have the same game.

## Principles

- **Words are enough.** No player ever needs to see code, a file, a key binding list or a setting to change anything. Experts can open the same files by hand and see them reload.
- **Alive before it is clever.** With no AI connected, the first cell still lives, divides and evolves. Nothing is a loading screen or a tutorial.
- **A wish never breaks the game.** Every change is built and tried out of sight. Only a version that lives replaces the one being played. Every earlier version can be returned to.
- **Everything is genome.** Anything the player sees, and everything the AI is told, is an ordinary file the AI can rewrite. The Rust core is in there too.
- **Any mind will do.** If it can read text and write text, it can drive Evolutio. No vendor is preferred or required, and none is named as the default.
- **The world carries on.** Creatures alive before a change are alive after it, unless the wish says otherwise.
- **The interface stays out of the way.** What the player sees is their game, plus one small coil.

## Words we use

| Word | Meaning |
|---|---|
| wish | what the player asks for |
| mind | the AI that carries out wishes |
| life | one saved version of the game (a commit) |
| litter | several variants grown from one wish, for the player to choose between |
| lineage | the tree of all lives |
| genome | the files that make up the game |
| seed | an exported game someone else can grow |
| keeper | the core's own protected pages: minds, limits, recovery |

In the interface use wish, version, and lineage sparingly, and plain verbs everywhere. A new player must understand every sentence on first read.

## Signature moments

### 1. First light
The window opens on a bright, empty, cool-white microscope field. One cell in the middle, clear as glass, trembling. Under it: **"This is alive. What should it become?"** and a place to type.

Touch the cell, or make a wish, and it divides. At that first division the light changes: the field floods with colour from the edges inward, over about two seconds, as when a coloured filter is swung into a microscope. The blank canvas has become a world. With reduced motion set, it is a plain cross-fade.

### 2. The coil
At rest the whole interface is a small coil, drawn as a single line like a fern tip, at the bottom centre. Click it, or press Ctrl/Cmd+E, and it unrolls into a line you type on. Send a wish and the line stays partly unrolled while the mind works, with one short sentence above it saying what is happening ("Teaching them to be afraid of light"). The game stays playable throughout. When the change arrives the line rolls back up.

### 3. The litter
The player can ask for three versions of a wish. The field parts into three round dishes, each a live variant running from the same moment of the same world. Watch them, touch them, choose one. The chosen dish opens to fill the window and the other two shrink away. They are not deleted: they remain in the lineage as branches that were not taken.

### 4. The lineage
The history of the game is drawn as what it is, a tree of life. It grows upward from the first cell. Each version carries a small round portrait of the game at that moment and the words that caused it. The living version is at the tip, and unchosen branches end early. Click any of them to go back and grow from there.

## Look

`docs/look/look.html` is a working reference. Match it or better it.

The subject is microscopy, specifically **Rheinberg illumination**: a coloured filter disc that lights the background one strong colour and the specimen another. That is the palette system. A world has a **filter pair**, one field colour and one specimen colour, and everything is made from those two: creatures, text, coil, tree.

- **Blank field** (before first light): `#E6EBEA` with ink `#17302F`.
- **First filter pair:** field `#5B1033` (deep wine), specimen `#B9F3DA` (pale mint). Shade the field from `#6E1640` at the optical centre to `#3C0820` at the edge.
- **More pairs**, for the mind and for eras: `#0B3F5E`/`#FFC48A`, `#1E4D2B`/`#FFB3C7`, `#3A2A6B`/`#F3E48B`, `#7A2E0E`/`#A9E4F5`.
- Specimen text on field must reach 4.5:1. The pairs live in `game/laws.json`, not in CSS literals, and the frame reads them, so the interface always belongs to the world.
- Creatures are translucent bodies with a bright refractive rim, soft inner organelles, and a slight colour fringe. They look wet and lit from behind. Never flat vector blobs, never neon glow on black.
- One typeface throughout: **Familjen Grotesk** (OFL, bundled). Sentence case. No uppercase labels, no letter-spaced captions, no monospace accents, no emoji.
- No cards, panels, borders or drop shadows in the frame. Text sits directly on the field. Where text must cross busy life, darken the field softly behind it.
- Corners and dishes are round because lenses are round. The coil's line is 2px with round ends, and the tree uses the same line.
- **Motion:** everything grows, unrolls or divides. Nothing slides in from a side or bounces. 200 to 450 ms, ease-out, except first light. Honour `prefers-reduced-motion`.
- **Sound:** off until the player first interacts, then quiet: soft water and pitched drops for births and deaths, generated in WebAudio. One mute control.

## The living simulation (vita)

Real evolution, not a cosmetic one.

- A 2D body of water with fields: light, nutrient, and waste, each diffusing on a grid.
- Creatures are soft bodies of joined round segments. A **body genome** grows them: segment kinds (body, leaf, mouth, spike, tail, eye, shell, store), sizes, angles, branching, symmetry, hue.
- A **brain genome**: a small recurrent network from senses (light, food, touch, eyes, own energy) to muscles.
- An energy economy. Leaves take energy from light, mouths eat detritus and flesh, everything costs upkeep, and bodies return to nutrient when they die.
- Reproduction with mutation. Heritable, selectable, no fitness function anywhere.
- Species by genetic distance, with names, first-seen time, population and ancestry.
- Deterministic from a seed. About 1,000 creatures at 60 steps a second in WebAssembly on an ordinary laptop.
- All constants are **laws**, plain JSON the mind can change: light, drag, mutation, costs, segment effects, temperature, world size.

### What the base game asks of the player
Very little, on purpose. You may touch the water: drop food, stir, move the light, pick a creature up, follow one. Now and then the world reaches a turning point, such as a crash, a first predator, or a species with eyes. The coil then stirs and offers two or three wishes that fit what just happened ("Let the hunters see in the dark"). They are invitations, not quests. Goals arrive when the player asks for them.

## What "100% modifiable" means

| Depth | What changes | How | Cost |
|---|---|---|---|
| Laws | numbers and rules of life | `game/laws.json`, `game/rules/*.js` | instant |
| Game | everything played: view, sound, controls, goals, genre | `game/` | instant |
| Frame | the coil, the lineage, the litter, first light | `frame/` | instant |
| Mind | how the AI thinks, what it knows, its tone | `mind/` | next wish |
| Core | the Rust simulation and the Rust kernel itself | `core/` | a rebuild, with the player's permission |

A wish may replace the simulation entirely. "Make it a card game" is a legitimate wish.

## Safety, honestly

The game runs code written by an AI, so the kernel is the boundary:

- Genome code runs in the webview with no network, no file access and no shell. It can reach only the kernel's small local API.
- API keys live in the operating system's keychain. Genome code can never read them or change where they are sent.
- The pages where minds, limits, recovery and core rebuilds are controlled belong to the kernel and are on a separate origin the game cannot read, script or frame.
- Every call to the AI counts toward one hourly limit the player can see and change, so a runaway game cannot run up a bill.
- Rebuilding the core runs native code. It always asks, in the keeper, in plain words.
- If the interface itself is broken by a change, the kernel notices within seconds and goes back. `Ctrl/Cmd+Shift+Backspace` always opens recovery, and so does starting with `--recover`.
