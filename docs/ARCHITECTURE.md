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
- The play origin is `http://127.0.0.1:<port>`. The keeper is `http://localhost:<port>`, a different host, so play cookies can neither reach it nor flood it.
- The play origin has a random token per run, exchanged once for an HttpOnly, SameSite=Strict cookie. The keeper uses **no cookies**: its pages are static and hold nothing private, its token arrives in the URL fragment, and every keeper API call carries the token in a header.
- Reject any request whose Host is not exactly the listener's own, and any non-GET request whose Origin is not that same origin.
- The play origin sends a CSP: `default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval'; connect-src 'self' data: blob:; frame-src 'self' blob:; form-action 'self'; base-uri 'self'; frame-ancestors 'self'`. **No response of any kind leaves without it**, including errors made by the HTTP library. Requests for service worker scripts are refused.
- The keeper sends `frame-ancestors 'none'`, a strict CSP, `Referrer-Policy: no-referrer` and `Cache-Control: no-store`. Its token is never present in anything the play origin can read.
- The native window keeps no browser storage between runs (evo.save is the only persistence), sends all traffic that is not loopback to a proxy that refuses it where the platform allows, and refuses navigation to anything except these two origins. Outside links open only through an authenticated keeper API call, from a fixed list of addresses built into the kernel or typed by the player on that page.
- In the window, `POST /api/keeper {page}` makes the *kernel* navigate the window to the keeper, and the keeper's Done button returns to the game. In `serve` mode it answers `{opened:false}` and the frame tells the player to use the link in the terminal. `serve` is for development and says so: a browser tab cannot be stopped from leaving the page.
- The recovery shortcut is handled by the native window, not by page script, and works while a page is stuck.
- **A stuck page.** The game, the frame and a trial share a thread. If six heartbeats in a row are missing (counted, never read off a clock, so waking the computer costs nothing), the kernel destroys the webview and makes a new one on the last good version. The same happens when the page is gone although the window should show the game (it crashed); a page that has just been opened gets a minute to load, and while Keeper is shown nothing is missing. **Done** in Keeper always makes the game page anew and signs it in, because its cookie does not come along from another site. In `serve` it can only say so in the terminal.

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

Writes survive a crash or a full disk at any point: write to a temporary file, flush, rename, and remove the temporary file on failure. Contents first, `current` last. A damaged line in `lives.jsonl` is skipped and reported, never a reason to drop later lines, and a copy is kept before any repair. Starting needs no write to succeed. One process at a time holds the folder's lock; a second launch says the game is already open.

A save belongs to the version that made it. Every save names its life, saves from candidates are refused, only ids of known lives are accepted, and the previous save is kept. Saves may be up to 64 MiB.

#### A world is never lost

Minds write the code that saves and loads, and they will get it wrong. So the promise is kept in layers, and no single mistake can end a world.

- **Loading tells the truth.** `evo.load()` gives `null` only when no save exists. If a save exists but cannot be fetched, it throws. `evo.load({ which: "previous" })` gives the one before.
- **A game never starts a new world while a save exists.** If the latest save does not open, it tries the previous one. If that fails too, it stops, says so in one sentence, and saves nothing. The bridge refuses `evo.save` until `evo.load()` has succeeded or returned `null`, and after the game calls `evo.cannotOpen(reason)`, which also makes a trial fail.
- **There is one save, with room for extras.** `evo.onSave` takes one handler; a second one is an error that a trial catches. Anything a rule or a score wants to remember goes through `evo.keep(name, value)` and `evo.kept(name)`: small JSON values, 256 KiB together, stored inside the same save and carried to the next version. Older saves without extras still open.
- **A birth waits for its save.** The running game answers a save request with the save, with "nothing to save", or with a failure. On failure, or after 10 seconds of silence, the birth is held: status `phase: "save-held"` with a plain reason. The player chooses `POST /api/birth {"action":"retry"}` or `{"action":"proceed"}`. The new version never opens on an older world without that choice.
- **The kernel keeps earlier moments.** Besides `latest` and `previous`, it keeps the save from each birth, and spaced checkpoints (about ten minutes, an hour, a day and a week old). Recovery in the keeper lists them with their age and can bring one back; the moment being replaced is kept as well. Old ones make room for new ones within a fixed size.
- **One window plays.** If a second window opens the same game, only one runs and saves. The other says so and offers to take over.

The frame learns from the kernel, not from the game, whether this is first light: `/api/status` has `fresh`, true only while there is one life and no save. A game that never says anything to the frame still gets the resting coil. A wish made with no mind connected is held by the kernel (`GET`, `PUT`, `DELETE /api/held-wish`), since the native window keeps no browser storage.

`genome/` is never written over while it holds something unrecorded. Whatever is there is first kept as a version (`fate: kept` when it did not pass its trial).

Hand edits: a watcher on `genome/` waits 400 ms after the last change, tries the result exactly as for a wish, then records it with `by: hand`. If it fails, the files are left as the person wrote them, the running game does not change, and the reason is shown. Changes made while the game was closed are found at start. If the current life moved during a hand trial, the edit is applied on top of the new life and tried again. Dotfiles, editor backups and system files are ignored. A file name that some systems cannot store is left out of the version and left on disk; the edits beside it are kept. A file that cannot be read is never deleted, and does not cost the other edits either.

## A wish, step by step

1. `POST /api/wish {text, litter: 1|3}` returns `{wish}`. One wish runs at a time. A second is queued.
2. The kernel makes a candidate per litter member in `nursery/` from the current life. Litter members grow at the same time; their trials take turns.
3. It builds the prompt from `mind/*.md`, `memory/player.md`, the file list, laws, world summary, recent lineage and the wish, and calls the mind.
4. It reads the reply as a stream, carries out the actions in order, and answers with their results as the next message. If any action in a reply failed, a `<done>` or `<try/>` in the same reply is ignored and the results go back. This repeats until `<done>`, a limit, or stop.
5. **Trial.** On `<try/>` and always at `<done>`, the frame loads the candidate in an off-screen iframe at `/at/<candidate>/game/`, with a copy of the current save. The probe reports errors, promise rejections, console errors, anything that failed to load, frames drawn, whether anything is visible, page visibility, and a portrait. A candidate lives if it shows its first picture within a generous limit, however slow the computer, and then stays free of errors for 3 seconds. Failures go back to the mind, at most 4 times. If the window is hidden, the trial waits and the player is told; that is not a failure. If the player goes to Keeper, the trial waits up to 30 minutes for them to come back and starts again. If the page is lost for another reason (a crash) twice in the window, or three times in `serve`, the version is given up, and the reason is shown once a page is back. A trial that stops the page is a stuck page (above): the wish fails and the mind is not asked again. If no game page is there, because the player is in Keeper or closed the tab, the finished version waits up to 30 minutes and is tried when they come back.
   A candidate that changed `frame/` or `bridge/` also has its frame tried in the same way.
6. **Birth.** The candidate becomes a life and `current` moves, but first the running game is asked to save, and the birth waits for that save (see "A world is never lost"). The new version loads it. For a litter, birth waits for the player's choice.
7. After a birth that touched `frame/` or `bridge/`, the frame must report itself alive within 8 seconds, or the kernel returns to the previous life, reloads the window itself, and says so. The unproven version and the one before it are written to disk, so this also holds after a restart.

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
- `vendor` fetches from the jsDelivr npm mirror only, by exact version, through the kernel, with a size cap and a time limit. `%` is refused in paths. It is the only way outside code enters.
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
- **Limits**, set in the keeper and enforced by the kernel for everyone, because the frame and the game share an origin and the kernel cannot tell who asked: calls to the mind per hour, of any kind (default 200), rounds per wish (default 24), in-game `ask` calls per hour (default 60), and characters per call. When a limit is reached the player is told which one and where to change it.
- A reply has a size limit and an idle time limit. Errors sent mid-stream, refusals and blocks are errors with a sentence the player can act on. A reply cut off by an output limit is never applied past the last whole action, and the mind is told it was cut off. No redirects.
- A preset for a command-line tool is offered only if its shell, file and outside tools are shown to be off with the exact arguments saved. Arguments are always a list.

## Play API

All JSON under `/api/`, events on `GET /api/events` (server-sent).

```
GET  /api/status                 {version, life, mind:{name}|null, wish|null, limits, mode}. wish includes its phase, any
                                 pending question and any litter waiting, so a reloaded frame can carry on.
                                 coreFallbackNotice is a sentence to show once after a switch to another core, or null
POST /api/core-fallback-ack      the frame has shown coreFallbackNotice, so it can be forgotten
POST /api/wish                   {text, litter}           -> {wish}
POST /api/wish/stop              {wish}
POST /api/wish/answer            {wish, text}
POST /api/choose                 {wish, life}
GET  /api/lives                  [life without tree]
POST /api/return                 {life}
GET  /api/portrait/<life>
GET  /api/save                   latest save for the current life, or its nearest ancestor (bytes)
GET  /api/save?which=previous    the save before it
POST /api/birth                  {action: retry|proceed} while a birth is held
GET/PUT/DELETE /api/held-wish    a wish waiting for a mind
PUT  /api/save?life=<id>         bytes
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
evo.save(bytesOrJson)         evo.load()                 evo.onSave(fn)   // called before a birth; one handler only
evo.keep(name, value)        evo.kept(name)             evo.cannotOpen(reason)
evo.ask(prompt, {system})     // async iterator of text, for games that want to talk to the mind
evo.suggest([wishes])         // the game offers wishes. The coil stirs
evo.filter({field, specimen}) // tells the frame which colours to wear
evo.away                      // true while the player types a wish, answers, looks at earlier versions or chooses
                              // between three dishes; evo.on("away", ({away}) => ...) tells when it changes
evo.trial                     // true when this copy is being tried out
```

## vita in the page

Raw WebAssembly exports with no wasm-bindgen, so a rebuild needs only cargo and the wasm32 target. `game/vita.js` wraps them:

```js
const world = await Vita.create({seed, laws})
world.step(n)                 world.time              world.laws(patch)
world.segments                // Float32Array view, 10 per segment: x, y, radius, angle, kind, hue, energy, creature index,
                              // parent (index of the parent segment in this same view, -1 for a root), flex (muscle now, -1 to 1)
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

The built-in binary is its own launcher. Before starting a rebuilt core it writes an unfinished-start count atomically to `cores/state.json` (always reloading fresh so a player's core change made while the child ran is never overwritten). The child reports progress through a single status file (`ready` on the first window page heartbeat, `healthy` after 5 minutes of continuous page-heartbeat and window-event-loop responsiveness, `closed` once the window loop itself is closing, also after `SIGTERM`/`SIGINT`, so a frozen window never says it; asked to end, it is ended after 10 seconds). Only `healthy`, or `closed` followed by the core ending by itself with exit code 0, clears the unfinished-start count. A core that is still there 10 seconds after `closed` is ended and stays counted; so does one that asks to be restarted (`75`) without a change of core. When the launcher was ended first, as at log-out, the next start reads the last word left in the status file. One launcher holds `cores/.launcher.lock` for as long as it looks after a core, so two copies never judge the same one, and if the count cannot be saved (a full or read-only disk) the built-in core opens at once and says why. An "already open" exit (`76`) undoes the count for that start and lets the launcher show the message. At two unfinished starts in a row — or immediately if the rebuilt core crashes or does not report `ready` within 20 seconds — the launcher switches back to the previous working core (or built-in), keeps the reverted core available for one-click restore in Keeper -> Core, and shows a one-time plain notice in the game frame (cleared from disk only after the page confirms display). A rebuild:

1. asks in the keeper, showing every difference from the shipped or last-approved core in plain words and warning on every request that Rust compilation runs native code;
2. finds cargo, or offers to download a private toolchain into the data folder;
3. stages only the shipped `genome/` alongside the approved `core/` files, verifies every staged `core/` file matches the approved hashes right before compiling, and builds the wasm engine and/or kernel;
4. runs the new kernel with `--self-test`;
5. switches to it automatically by reopening the window (never passing `--recover` on), and falls back automatically if it does not start or finish cleanly.

The built-in kernel is never overwritten, and `--recover` always runs it directly, so there is always one that works.
