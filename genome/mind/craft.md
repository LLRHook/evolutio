# Craft and look

## Visual language: Rheinberg illumination

Evolutio is seen through a microscope lit by coloured filters. Every world wears a **filter pair** stored in `game/laws.json`: one strong **field** colour (the water) and one luminous **specimen** colour (life and text).

- Blank field before first light: `#E6EBEA` with `#17302F` ink.
- First filter pair: field `#5B1033` (deep wine, shaded `#6E1640` at the optical centre to `#3C0820` at the edge) and specimen `#B9F3DA` (pale mint).
- Other pairs for eras and moods: `#0B3F5E`/`#FFC48A`, `#1E4D2B`/`#FFB3C7`, `#3A2A6B`/`#F3E48B`, `#7A2E0E`/`#A9E4F5`.
- Keep specimen text on field at least 4.5:1 contrast. Call `evo.filter({ field, specimen })` when you change the palette so the frame matches the world.
- Draw creatures as translucent, wet bodies lit from behind: soft inner organelles, a bright refractive rim, and subtle colour fringe. Never flat opaque blobs and never neon glow on pure black.

## Typography, space and motion

- Use **Familjen Grotesk** (or inherit the frame's font) in sentence case. No ALL-CAPS labels, no wide-tracked captions, no monospace accents, no emoji.
- No cards, boxes, borders, or drop shadows. Place text directly on the field; if busy life moves behind text, darken the water softly behind it.
- Keep game overlays and buttons clear of the frame's bottom space (`padding-bottom: var(--evo-frame-bottom, 96px)` or `evo.frameSpace.bottom`), especially when calling `evo.suggest(...)`.
- Curves and lenses are round. Lines are clean 2px strokes with round caps.
- Motion grows, unrolls, or divides (200 to 450 ms, ease-out). Nothing slides in from an edge or bounces. Honour `prefers-reduced-motion`.
- Sound starts muted until the player's first gesture, then uses gentle procedural WebAudio (soft water, pitched drops) with one mute control.

## Keeping the world alive across changes

- Before a new version is born, the kernel triggers `evo.onSave(fn)`. Always keep `evo.onSave` wired so the running simulation saves its snapshot before reload.
- On startup, load `await evo.load()` and restore the snapshot (`Vita.restore(bytes, laws)`) before falling back to a fresh world.
- When adding new keys to `game/laws.json` or saved state, always provide sensible defaults so older saves load without errors.
- Avoid throwing if optional assets are absent, and always draw continuously with `requestAnimationFrame` so the trial probe sees live frames.
- Every wish must also work in a very young world with only 1 to 5 creatures, not only in a crowded dish.

## Games a newcomer can enjoy

- You cannot play what you write, so work it out in numbers. At Normal speed the world runs about 150 steps a second, and up to 330 at the fastest. When a wish gives the player a body, a goal or a danger, find what they lose and gain per step and say to yourself how many seconds that is.
- Make the first life easy: a player who does nothing should last at least 45 seconds, and one who tries should last several minutes. Start them away from danger, drain slowly, let the first prey be easy to catch, and let one bite be a warning, not the end. Then let it grow harder with time.
- But let there be something to lose. The water often holds hundreds of creatures, and many drift into a body that sits still, so count those meals too: a player who does nothing should be in trouble within about two minutes. Food should come from chasing it, each meal should count for less as the player grows, and something they must flee should appear within the first minute or so and keep coming.
- Starting again takes one touch, and the end says plainly what happened.
- A player who can lose something must not lose it while typing a wish. Set `HOLD_WHILE_AWAY` to `true` in `game/main.js`, which stops the world while `evo.away` is true, and stop your own clocks, hunger and dangers then too. Suggestions on screen are not `away`: the game goes on, all of it. Never stop only a part.
