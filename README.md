# Evolutio

Evolutio is a living dish of artificial creatures that evolve on their own and reshape the game from your wishes. Write what you want in plain words, and the AI you connect rewrites the running game while carrying your living world across.

![Evolutio under Rheinberg illumination](docs/evolutio.png)

## How to start

Download the latest build for your system from the Releases page:

- **Linux**: `Evolutio-<version>-x86_64.AppImage` (portable) or `evolutio_<version>_amd64.deb` (Debian / Ubuntu).
  - AppImage: `chmod +x Evolutio-*.AppImage && ./Evolutio-*.AppImage`
    The AppImage does not bundle WebKitGTK; it uses your system's WebKitGTK 4.1 and GTK 3 libraries (Debian / Ubuntu: `libwebkit2gtk-4.1-0 libgtk-3-0`; Fedora: `webkit2gtk4.1 gtk3`; Arch Linux: `webkit2gtk-4.1 gtk3`). If either library is missing, Evolutio prints the exact install command at start.
  - Debian / Ubuntu: `sudo apt install ./evolutio_*_amd64.deb` then launch **Evolutio**.
- **Windows**: `Evolutio-<version>-windows-x86_64-setup.exe` (installer) or `Evolutio-<version>-windows-x86_64-portable.zip`.
- **macOS**: `Evolutio-<version>-macos-arm64.dmg` (Apple Silicon) or `Evolutio-<version>-macos-x86_64.dmg` (Intel), or the matching `.app.zip`.

When Evolutio opens, you see one living cell in clear water. Touch the water or write a wish to begin. Even without an AI connected, the cell divides, mutates, and forms new species on its own. Click the small coil at the bottom centre (or press **Ctrl+E** / **Cmd+E** on macOS) whenever you want to speak to the game, or ask for **Three versions** to compare three living variations side by side before choosing one.

<p><img src="docs/evolutio-litter.png" alt="Three evolved versions waiting to be chosen" width="640"></p>

### Opening unsigned builds on Windows and macOS

Release builds are currently **unsigned**. Your operating system will show a warning the first time you open Evolutio:

- **Windows (SmartScreen)**: Windows will display *"Windows protected your PC"*. Click **More info**, then click **Run anyway**.
- **macOS (Gatekeeper)**: macOS will say Evolutio *"cannot be opened because the developer cannot be verified"* (or *"Apple could not verify"*).
  1. Drag `Evolutio.app` to **Applications** (or unzip it).
  2. Right-click (or Control-click) `Evolutio.app` and choose **Open**, then click **Open** in the confirmation dialog.
  3. On newer macOS versions, if **Open** is not offered directly, open **System Settings -> Privacy & Security**, scroll to the Security section, and click **Open Anyway**.

You can also verify any downloaded file against the release's `SHA256SUMS.txt` checksums and GitHub build provenance attestations before opening it.

---

## Connecting an AI

Evolutio works with whichever AI you already use. No provider is built in or preferred.

1. Open the coil and choose **Minds** (or write a wish first: Evolutio holds your wish safely and starts it automatically as soon as an AI is connected).
2. The Keeper asks **"Which AI do you use?"** and puts anything already available on your computer first:
   - **Local AI apps** running on your computer (LM Studio, Ollama)
   - **Installed AI tools** already signed in on your computer (Claude Code)
   - **Hosted services** with an account key (Anthropic, Google Gemini, OpenAI, OpenRouter)
   - **Other (advanced)** for custom servers or other command-line tools
3. Follow the short step-by-step instructions. Evolutio tests the connection automatically, returns you to the game, and carries out any held wish.

---

## What it may cost

- **Playing with no AI**, or with a **local AI app** on your own computer (LM Studio, Ollama), costs nothing.
- **Hosted AI services** charge per call through your own account at the provider's published rates. One wish typically takes a few calls; asking for **Three versions** multiplies that by three.
- To prevent surprises, Evolutio enforces limits in **Keeper -> Limits** across both your wishes and any in-game AI questions (defaults: 200 mind calls per hour, 24 steps per wish, 60 in-game questions per hour, 10-minute reply timeout with **Stop** always available).

---

## What is and is not safe

Because an AI writes code that runs inside your game, Evolutio separates the game from the rest of your computer:

- **Sandboxed game**: Game code runs in an isolated native webview with no internet access, no direct filesystem access, and no shell. It can only talk to Evolutio's small local API.
- **Protected keys and controls**: Secret keys are stored in your operating system's keychain (or a private user-only `0600` file if no keychain is available) and are never visible to the game. The Keeper pages live on a separate origin the game cannot read, script, or frame.
- **Tested before replacing**: Every change is tried out of sight first. If a change crashes or draws a blank screen, your living game stays untouched. If saving before switching to a new version fails, Evolutio holds the birth and asks you what to do instead of silently opening an older world.
- **Rebuilding the Rust core**: If a wish asks to rebuild Evolutio's own Rust simulation or kernel (`Keeper -> Core`), that compiles and runs native code on your computer. Evolutio checks what this computer can build before starting, always asks your explicit permission in plain words first, tests rebuilt kernels with `--self-test`, checks that they start cleanly within 20 seconds, and never overwrites the built-in core.
- **Seeds from other people**: Shared `.evolutio` seeds are treated as untrusted. Evolutio enforces size, entry, and path limits, refuses links, grows the seed in a separate tree without replacing your own game, and never keeps or builds foreign Rust core code without a separate explicit permission.
- **Development browser mode (`evolutio serve`)**: Running in a regular browser tab cannot block outside navigation the way the native window does; use the native app for normal play.

---

## Going back and sharing

- **Lineage**: Open the coil and choose **Lineage** to see every version of your game as a growing tree of round portraits. Click any earlier version to return to it and branch in a new direction. Nothing later is erased.
- **Emergency recovery**: Press **Ctrl+Shift+Backspace** (**Cmd+Shift+Backspace** on macOS) at any time, even if a change broke the screen or froze the game, or start Evolutio with `evolutio --recover`. In **Recovery** you can return to any earlier version or bring back an earlier saved moment of your world (the moment you replace is kept too).
- **Seeds**: Open **Seeds** in the Keeper to export your game as a single `.evolutio` file (with or without your living world; your personal notes in `memory/player.md` are never exported unless you explicitly check the box) or grow a seed someone shared with you.

---

## Looking inside

Evolutio is a small Rust workspace paired with plain browser ES modules (no Node or bundler required to build or run):

```
core/
  vita/      Deterministic artificial-life simulation (native + wasm32)
  kernel/    Native window (tao + wry), dual-origin loopback servers, store, minds, wish loop, keeper, core rebuilds, seeds
  xtask/     Build helper (`cargo xtask wasm`, `cargo xtask build`)
genome/
  game/      WebGL2 Rheinberg renderer, rules, sound, controls, save wrapper
  frame/     The coil, first light, lineage tree, litter dishes, trial host
  bridge/    `evo.js` bridge between game/frame and kernel
  mind/      Guides and protocol read by the connected AI
  memory/    What the game has learned about its player
```

### Building from source

Requires Rust (with the `wasm32-unknown-unknown` target) and, on Linux, GTK 3 and WebKit2GTK 4.1 development headers (`libgtk-3-dev`, `libwebkit2gtk-4.1-dev`).

```bash
cargo xtask build --release
./target/release/evolutio --self-test
./target/release/evolutio            # native window
./target/release/evolutio serve      # headless servers for browser development
```

You can also edit files directly inside `<data-dir>/genome/`; Evolutio watches for changes, runs the same trial, and reloads live if they work.

Further technical docs: [docs/DESIGN.md](docs/DESIGN.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/KERNEL.md](docs/KERNEL.md), [docs/PLAY.md](docs/PLAY.md), [docs/VITA.md](docs/VITA.md), and [docs/RELEASING.md](docs/RELEASING.md).

---

## Licensing and third-party notices

A project licence for Evolutio itself has not been published yet; all rights remain with the project owner until a licence is added.

Full licence texts and notices for all bundled third-party Rust crates and the Familjen Grotesk typeface (SIL Open Font License 1.1) are collected in [THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES), shipped inside every release package, and linked from the Keeper footer.
