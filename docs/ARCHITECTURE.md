# Evolutio: architecture and contracts

This file is binding. When code and this file disagree, fix one of them in the same commit.

## Shape

```
core/                Rust workspace (also embedded into the binary and copied into every genome as core/)
  vita/              the simulation. no_std-friendly logic, no I/O. Builds native (tests) and wasm32 (game)
  kernel/            the evolutio binary: window, servers, store, minds, wish loop, keeper, recovery
  xtask/             build helper: wasm build, embed assets, packaging
genome/              the first genome, embedded in the binary, copied to the player's data folder on first run
  game/              what is played. entry: game/index.html
  frame/             coil, lineage, litter, first light. entry: frame/index.html
  bridge/evo.js      the small library game and frame use to talk to the kernel
  engine/vita.wasm   built from core/vita (git-ignored, produced by xtask)
  mind/              what the AI is told: self.md, craft.md, protocol.md, world.md
  memory/player.md   what the game has learned about its player
```

Workspace root `Cargo.toml` is at the repo root. Pure Rust dependencies are preferred, and a C toolchain must not be required beyond what wry itself needs. No Node, npm or bundler is needed at build time or run time. Genome code is plain ES modules.

## Kernel processes

`evolutio` opens one native window (wry + tao) and serves two loopback HTTP origins on 127.0.0.1 with different ports:

- **play origin**: frame, game, bridge, engine, API. The port is remembered between runs.
- **keeper origin**: kernel-embedded pages only.

`evolutio serve` runs the same servers with no window and prints both links. Tests and browsers use this mode. `--data <dir>` overrides the data folder, `--recover` opens recovery, `--version` and `--self-test` exit.

### Origin rules
- Each origin has its own random token per run, exchanged once for an HttpOnly, SameSite=Strict cookie. The two cookies have different names, because cookies ignore ports.
- Reject any request whose Host is not exactly `127.0.0.1:<port>` for that listener, and any non-GET request whose Origin is not that same origin.
- The play origin sends a CSP: `default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval'; connect-src 'self' data: blob:; frame-src 'self' blob:; form-action 'self'; base-uri 'self'; frame-ancestors 'self'`. No outside network.
- The keeper sends `frame-ancestors 'none'`, a strict CSP, `Referrer-Policy: no-referrer` and `Cache-Control: no-store`. Its token is never present in anything the play origin can read.
- The native window refuses navigation to anything except these two origins. External links open in the system browser only from keeper pages.
- In the window, `POST /api/keeper {page}` makes the *kernel* navigate the window to the keeper, and the keeper's Done button returns to the game. In `serve` mode it answers `{opened:false}` and the frame tells the player to use the link in the terminal.

## Store

Data folder: the OS app data directory + `Evolutio`.

```
genome/            working copy of the current life. Editing it by hand works, see below
objects/<sha256>   file contents
lives.jsonl        append-only, one life per line
current            id of the current life (written atomically)
saves/<life>/      world saves
nursery/<id>/      candidates being grown
portraits/<life>.webp|png
minds.json         minds without secrets. limits.json, port, log/
cores/             rebuilt kernels
```

A **life**: `{id, parent, wish, title, note, by, at, tree:{path:sha256}, fate, litter?}`. `by` is `first`, `hand`, `seed` or a mind's name. `fate` is `born`, `sibling` (an unchosen litter member) or `stillborn` (failed, kept for diagnosis and hidden by default). A life is never rewritten. Going back sets `current` to that life, and the next wish grows from it, so the lineage is a tree.

Writes survive a crash at any point: write to a temporary file, flush, rename. On start, repair a torn last line of `lives.jsonl`.

Hand edits: a watcher on `genome/` waits 400 ms after the last change, tries the result exactly as for a wish, then records it with `by: hand`. If it fails, the files are left as the person wrote them, the running game does not change, and the reason is shown.

## A wish, step by step

1. `POST /api/wish {text, litter: 1|3}` returns `{wish}`. One wish runs at a time. A second is queued.
2. The kernel makes a candidate per litter member in `nursery/` from the current life.
3. It builds the prompt from `mind/*.md`, `memory/player.md`, the file list, laws, world summary, recent lineage and the wish, and calls the mind.
4. It reads the reply as a stream, carries out the actions in order, and answers with their results as the next message. This repeats until `<done>`, a limit, or stop.
5. **Trial.** On `<try/>` and always at `<done>`, the frame loads the candidate in an off-screen iframe at `/at/<candidate>/game/`, with a copy of the current save. The probe reports errors, promise rejections, console errors, frames drawn, and a portrait. A candidate lives if it stays free of errors and draws frames for 3 seconds. Failures go back to the mind, at most 4 times.
   A candidate that changed `frame/` or `bridge/` also has its frame tried in the same way.
6. **Birth.** The candidate becomes a life, `current` moves, the running game is asked to save, and the new version loads that save. For a litter, birth waits for the player's choice.
7. After a birth that touched `frame/` or `bridge/`, the frame must report itself alive within 8 seconds, or the kernel returns to the previous life and says so.

If no frame is connected, the trial is impossible. The wish fails with a clear message. Never skip a trial silently.

## The protocol a mind speaks

Plain text, so any model works, with no tool-calling support needed. Text outside tags is thinking and is not shown. Tags start at the beginning of a line. A closing `</write>`, `</old>`, `</new>` or `</change>` is on its own line.

```
<say>One short sentence for the player.</say>
<list path="game"/>
<read path="game/main.js"/>
<find text="mutation" path="game"/>
<write path="game/rules/fear.js">
...whole file...
</write>
<change path="game/laws.json">
<old>
exact existing text, found once
</old>
<new>
replacement
</new>
</change>
<remove path="game/rules/old.js"/>
<vendor package="three@0.170.0" file="build/three.module.js" as="game/vendor/three.js"/>
<try/>
<build/>
<ask>A question for the player, only when the wish cannot be guessed.</ask>
<done title="Short name">One sentence: what is different now.</done>
```

- Paths are relative to the genome, normalised, and may not leave it. Refuse symlinks, absolute paths, `..`, drive letters and Windows device names.
- `vendor` fetches from the jsDelivr npm mirror only, by exact version, through the kernel, with a size cap. It is the only way outside code enters.
- `build` compiles `core/`. It needs permission in the keeper.
- Unknown or malformed tags produce a helpful error for the mind, never a crash and never a partial write.
- Reads are capped in size, with a way to ask for a line range (`lines="1-200"`).

## Minds

A mind is one of these kinds. All expose the same thing: messages in, streamed text out, cancellable.

| Kind | Reaches |
|---|---|
| `openai` | any OpenAI-compatible chat endpoint, by base URL: hosted services, OpenRouter, Ollama, LM Studio, llama.cpp, vLLM |
| `anthropic` | Messages API |
| `gemini` | generateContent streaming |
| `command` | any program that reads a prompt on stdin and prints text. Presets for AI command-line tools found on the machine |

- Discovery in the keeper: probe local servers on their usual ports, look for known commands on PATH, and note provider keys in the environment. Offer what is found, in alphabetical order, with none preferred. Model lists come from the provider at run time, never from a list in the source.
- Keys go to the OS keychain. If there is none, use a file readable only by the user and say so on the page. Keys never appear in logs, errors, the play origin or the genome.
- A key is bound to its base URL. Changing the URL clears the key. Only keeper pages can add, change or select minds.
- `command` minds run directly with an argument list, never through a shell, in an empty temporary folder, with a timeout. Presets must disable the tool's own file editing and shell use where it offers a way to.
- **Limits**, set in the keeper: rounds per wish (default 24), wishes started by game code per hour (default 0), in-game `ask` calls per hour (default 60) and characters per call.

## Play API

All JSON under `/api/`, events on `GET /api/events` (server-sent).

```
GET  /api/status                 {version, life, mind:{name}|null, wish|null, limits, mode}
POST /api/wish                   {text, litter}           -> {wish}
POST /api/wish/stop              {wish}
POST /api/wish/answer            {wish, text}
POST /api/choose                 {wish, life}
GET  /api/lives                  [life without tree]
POST /api/return                 {life}
GET  /api/portrait/<life>
GET  /api/save                   latest save for the current life, or its nearest ancestor (bytes)
PUT  /api/save                   bytes
POST /api/ask                    {system?, prompt} -> streamed text (in-game use of the mind)
POST /api/keeper                 {page: "minds"|"limits"|"recovery"|"seeds"|"core"}
POST /api/probe                  probe reports
POST /api/alive                  frame heartbeat

events: status, say, action, trial, litter, born, stillborn, ask, failed, returned, hand
```

`/at/<id>/...` serves the files of any life or candidate. The kernel adds `/_probe.js` as the first script in any HTML it serves from `game/`.

## bridge/evo.js

```js
evo.wish(text, {litter})      evo.on(event, fn)          evo.lives()   evo.goTo(life)
evo.save(bytesOrJson)         evo.load()                 evo.onSave(fn)   // called before a birth
evo.ask(prompt, {system})     // async iterator of text, for games that want to talk to the mind
evo.suggest([wishes])         // the game offers wishes. The coil stirs
evo.filter({field, specimen}) // tells the frame which colours to wear
evo.trial                     // true when this copy is being tried out
```

## vita in the page

Raw WebAssembly exports with no wasm-bindgen, so a rebuild needs only cargo and the wasm32 target. `game/vita.js` wraps them:

```js
const world = await Vita.create({seed, laws})
world.step(n)                 world.time              world.laws(patch)
world.segments                // Float32Array view: x, y, radius, angle, kind, hue, energy, creature index (8 per segment)
world.creatures               // typed views: id, species, x, y, vx, vy, energy, age, generation, first segment, count
world.field(name)             // Float32Array grid plus width and height
world.species()               // [{id, name, parent, population, firstSeen, traits}]
world.spawn(genome, x, y)     world.kill(i)   world.push(i, fx, fy)   world.feed(x, y, amount)   world.stir(x, y, dx, dy)
world.pick(x, y)              world.inspect(i)  // genome and senses in readable form
world.snapshot()              Vita.restore(bytes, laws)
world.events()                // births, deaths, kills, new species since the last call
```

Snapshots carry a version and stay readable by later engines. Rules in `game/rules/*.js` export `{name, every, apply(world)}` and run between steps.

## Rebuilding the core

The binary is its own launcher. At start it reads `cores/current`. If that names a rebuilt kernel that has not failed to start twice, it runs that one instead. A rebuild:

1. asks in the keeper, showing what changed in plain words;
2. finds cargo, or offers to download a private toolchain into the data folder;
3. builds the wasm engine and the kernel from the genome's `core/`;
4. runs the new kernel with `--self-test`;
5. switches to it on restart, and returns to the previous one if it is not alive within 20 seconds.

The built-in kernel is never overwritten, so there is always one that works.
