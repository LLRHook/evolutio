# Evolutio

Evolutio is a living dish of artificial creatures that evolve on their own and reshape the game from your wishes. Write what you want in plain words, and the AI you connect rewrites the running game while carrying your living world across.

![Evolutio under Rheinberg illumination](docs/evolutio.png)

## How to start

Download the latest build for your system from the [Releases page](https://github.com/LLRHook/evolutio/releases/latest):

- **Linux**: `Evolutio-<version>-x86_64.AppImage` (portable) or `evolutio_<version>_amd64.deb` (Debian / Ubuntu).
  - AppImage: `chmod +x Evolutio-*.AppImage && ./Evolutio-*.AppImage`
    The AppImage does not bundle WebKitGTK; it uses your system's WebKitGTK 4.1 and GTK 3 libraries (Debian / Ubuntu: `libwebkit2gtk-4.1-0 libgtk-3-0`; Fedora: `webkit2gtk4.1 gtk3`; Arch Linux: `webkit2gtk-4.1 gtk3`). If either library is missing, Evolutio prints the exact install command at start.
  - Debian / Ubuntu: `sudo apt install ./evolutio_*_amd64.deb` then launch **Evolutio**.
  - Sound needs GStreamer's "good" plug-ins (Debian / Ubuntu: `gstreamer1.0-plugins-good`; Fedora: `gstreamer1-plugins-good`; Arch Linux: `gst-plugins-good`). Without them the game runs silently.
- **Windows**: `Evolutio-<version>-windows-x86_64-setup.exe` (installer) or `Evolutio-<version>-windows-x86_64-portable.zip`.
  - Uses the **Microsoft Edge WebView2 Runtime** (already included with Windows 11 and updated Windows 10; if missing on an older Windows 10 install, Evolutio shows a message directing you to install it from Microsoft).
- **macOS**: `Evolutio-<version>-macos-arm64.dmg` (Apple Silicon) or `Evolutio-<version>-macos-x86_64.dmg` (Intel), or the matching `.app.zip`.

When Evolutio opens, you see one living cell in clear water. Touch the water or write a wish to begin. Even without an AI connected, the cell divides, mutates, and forms new species on its own. Click the small coil at the bottom centre (or press **Ctrl+E** / **Cmd+E** on macOS) whenever you want to speak to the game, or ask for **Three versions** to compare three living variations side by side before choosing one.

<p><img src="docs/evolutio-litter.png" alt="Three evolved versions waiting to be chosen" width="640"></p>

### Opening unsigned / unnotarised builds on Windows and macOS

Windows release builds are currently **unsigned**, and macOS release bundles are **ad-hoc signed but not notarised with Apple**. Your operating system will block the first launch:

- **Windows (SmartScreen)**: Windows displays *"Windows protected your PC"*. Click **More info**, then click **Run anyway**.
- **macOS 15 Sequoia (Gatekeeper)**:
  1. Drag `Evolutio.app` to **Applications** (or unzip it) and try to open it once.
  2. macOS displays a warning that Apple could not verify `Evolutio.app` for malware. Click **Done** (or **OK**).
  3. Open **System Settings -> Privacy & Security**, scroll down to the **Security** section, and click **Open Anyway** (this button stays available for about an hour after the blocked launch).
  4. Confirm with your Mac login password or Touch ID, then click **Open**. Evolutio is then saved as an exception and opens normally.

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
- **Rebuilding the Rust core**: If a wish asks to rebuild Evolutio's own Rust simulation or kernel (`Keeper -> Core`), that compiles and runs native code that can do anything on your computer. Evolutio checks what this computer can build before starting, stages only the shipped `genome/` alongside the approved `core/` files, lists every core difference (including build scripts, dependency changes, and code from shared seeds) in plain words, verifies the staged files match what you allowed right before building, and always asks your explicit permission first. Rebuilt kernels must pass `--self-test` and report alive from the game window within 20 seconds; before starting a rebuilt core the built-in launcher records an unfinished start that clears only when you close Evolutio normally or after 5 minutes of continuous window and page health. If a rebuilt core fails to become ready, or has two unfinished starts in a row (including freezes, later crashes, power cuts, or closing itself unexpectedly), Evolutio switches back to the previous working core, tells you once on screen, and keeps your rebuilt core available to restore in one click in **Keeper -> Core**. The built-in core is never overwritten, and starting with `evolutio --recover` (or the **Recover Evolutio** / **Evolutio Recovery** shortcut on Linux and Windows) always runs the built-in core directly.
- **Seeds from other people**: Shared `.evolutio` seeds are treated as untrusted. Evolutio validates the entire archive before touching disk, enforces size, entry, and path limits, refuses links and conflicting or Unicode/case-colliding names, grows the seed in a separate tree without replacing your own game, uses Evolutio's built-in `mind/` guides unless you explicitly tick the option to use the seed's, leaves out everything under `memory/` from a stranger's seed, and never keeps or builds foreign Rust core code without separate explicit permission.
- **Development browser mode (`evolutio serve`)**: Running in a regular browser tab cannot block outside navigation the way the native window does; use the native app for normal play.

---

## Going back and sharing

- **Lineage**: Open the coil and choose **Lineage** to see every version of your game as a growing tree of round portraits. Click any earlier version to return to it and branch in a new direction. Nothing later is erased.
- **Emergency recovery**: Press **Ctrl+Shift+Backspace** (**Cmd+Shift+Backspace** on macOS) at any time, even if a change broke the screen or froze the game, or launch **Recover Evolutio** (Linux desktop action) / **Evolutio Recovery** (Windows Start menu) / `evolutio --recover`. In **Recovery** you can return to any earlier version or bring back an earlier saved moment of your world (the moment you replace is kept too).
- **Seeds**: Open **Seeds** in the Keeper to export your game as a single `.evolutio` file, saved in your Downloads folder, or your home folder if there is none (with or without your living world; your personal notes in `memory/player.md` are never exported unless you explicitly check the box) or grow a seed someone shared with you.

---

## Looking inside

Evolutio is a small Rust workspace paired with plain browser ES modules (no Node or bundler required to build or run):

```
core/
  vita/      Deterministic artificial-life simulation (native + wasm32)
  kernel/    Native window (tao + wry), dual-origin loopback servers, store, minds, wish loop, keeper, core rebuilds, seeds
  xtask/     Build helper (`cargo xtask wasm`, `cargo xtask skies`, `cargo xtask build`)
genome/
  game/      WebGL2 Rheinberg renderer, rules, sound, controls, save wrapper
  frame/     The coil, first light, lineage tree, litter dishes, trial host
  bridge/    `evo.js` bridge between game/frame and kernel
  mind/      Guides and protocol read by the connected AI
  memory/    What the game has learned about its player
```

### Try two skies

Watch the same creatures for twenty seconds under two different lights. Pick **Brighter** or **Dimmer** for the second world, or **Same** to check that both sides stay in step. Drag the time slider back to see where the two groups first diverge. Try it with all five starting worlds.

Build the comparison with the Rust setup below. Open `dist/two-skies.html` in a recent browser. The whole game is in that one file, including the engine and its licence notices. It works offline, uses no AI and leaves your saved world alone. A simpler drawing mode is available automatically without WebGL 2.

```bash
cargo xtask skies
# Optional check with Node 22 or later
node tests/browser/check_skies.mjs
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

## Licence and third-party notices

Evolutio is released under the [MIT licence](LICENSE): use it, change it and share it, as long as its copyright notice stays with the copies.

Full licence texts and notices for all bundled third-party Rust crates and the Familjen Grotesk typeface (SIL Open Font License 1.1) are collected in [THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES), shipped inside every release package, and linked from the Keeper footer.
