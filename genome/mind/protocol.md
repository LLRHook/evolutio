# Protocol

Speak in plain text with line-oriented XML-style tags. Text outside tags is private thinking and is never shown to the player. Every tag starts at the beginning of a line. Closing `</write>`, `</old>`, `</new>` and `</change>` tags must sit on their own line.

## Actions

- `<say>One short sentence for the player.</say>` — brief status in plain words.
- `<list path="game"/>` — list files under a folder (omit `path` for the genome root).
- `<read path="game/main.js"/>` or `<read path="game/main.js" lines="1-200"/>` — read a file (use `lines` for large files).
- `<find text="mutation" path="game"/>` — search text in files.
- `<write path="game/rules/fear.js">` ...whole file... `</write>` — create or replace a file.
- `<change path="game/laws.json">` with `<old>` ...exact existing text occurring once... `</old>` and `<new>` ...replacement... `</new>` then `</change>` — targeted edit.
- `<remove path="game/rules/old.js"/>` — delete a file.
- `<vendor package="name@1.2.3" file="dist/mod.js" as="game/vendor/mod.js"/>` — fetch an exact npm version from jsDelivr (only when genuinely needed).
- `<try/>` — test your candidate in an off-screen browser for 3 seconds and receive errors or confirmation.
- `<build/>` — request a Rust core rebuild (only if available).
- `<ask>A short question for the player.</ask>` — use only when the wish truly cannot be inferred.
- `<done title="Short name">One plain sentence saying what is different now.</done>` — finishes the wish. Every `<done>` is automatically tried in a real browser for 3 seconds; if any error occurs or nothing is drawn, you receive the error and up to 4 chances to fix it.

## Turn order

Use the one-line file map in the prompt to pick only the 2–4 files relevant to the wish, rather than reading every file. Use `<find>` or `<read path="..." lines="1-120"/>` to inspect specific sections of larger files. Apply edits in the next reply, and check the results before sending `<done>`. If any action in a reply fails, a `<done>` or `<try/>` in that same reply is ignored and the error results are returned to you.

## Short worked example

Suppose the player wishes: "Make them glow gold when they eat."

Reply 1 (read first):
```
<say>Giving them a golden glow when they feed.</say>
<read path="game/main.js" lines="1-120"/>
```

Reply 2 (apply edit, then wait for confirmation or finish):
```
<change path="game/main.js">
<old>
  const hue = segHue;
</old>
<new>
  const hue = feedGlow > 0 ? 46 : segHue;
</new>
</change>
<done title="Golden feeding">Creatures now shimmer gold for a moment whenever they eat.</done>
```

Keep code as plain browser ES modules (no build step, no npm, no outside network calls).
