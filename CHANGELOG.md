# Changelog

All notable changes to Evolutio are recorded here.

## [0.1.0] - Unreleased

### Added
- **Living artificial-life world (`core/vita` + `genome/game`)**: A deterministic WebAssembly simulation of evolving segmented creatures with muscles, eyes, touch, chemosensors, fields, predation, shell armour, and species naming, presented under a WebGL2 Rheinberg microscope with gentle sound and direct feed, stir, inspect, and follow interactions.
- **The coil and first light (`genome/frame`)**: A single living line interface for making wishes, answering questions from the AI, choosing among a litter of three variants, and browsing or branching the full version lineage.
- **Streaming real AI minds (`core/kernel`)**: Support for Anthropic, Gemini, OpenAI-compatible services (including OpenRouter and local Ollama / LM Studio servers), and locked-down local AI command-line tools. Includes live streaming progress, thinking keep-alives, prompt prefix caching, automatic retry on transient network faults, a single configurable reply timeout, and plain-language error messages.
- **Guided Keeper setup and safety**: Cookie-free loopback Keeper (`/minds`, `/limits`, `/recovery`, `/seeds`, `/core`) with plain-language AI connection steps, OS keychain storage with strict `0600` file fallback, hourly and per-wish limits, and round portraits in Recovery.
- **Safe trials, hand edits, and automatic rollback**: Off-screen trial sandbox that waits for slow machines to draw their first visible picture and verifies 3 seconds of error-free visible output, rejects blank screens, preserves work on failed attempts so "Try again" continues where the mind left off, watches direct edits in the genome folder, and automatically rolls back broken interface updates.
- **World persistence and recovery moments**: Single-window lock to prevent accidental overwrites, automatic rotation to a previous save on failure, held births if saving before switching fails (surviving restarts), kernel-persisted held wishes, plain-language disk-full messages without filesystem paths, and spaced world checkpoints in Recovery that keep any moment you replace.
- **In-game core rebuilds (`/core`)**: Opt-in rebuilding of the WebAssembly simulation engine (`core/vita`, no restart) and native Rust kernel (`core/kernel`, verified with `--self-test` and supervised by the self-launching binary with 20-second alive checks and automatic crash/hang fallback), plus private Rust toolchain installation inside the data folder.
- **Shareable seeds (`/seeds`)**: Export any version as a single `.evolutio` file with or without its living world (keeping `memory/player.md` private unless explicitly included), and safely inspect and grow untrusted seeds into a new lineage tree without replacing the player's own game or building foreign core code without explicit permission.
- **Cross-platform builds and packages**: Automated CI and release workflows for Linux (`.AppImage`, `.deb`), Windows (installer and portable `.zip`), and macOS (Apple Silicon and Intel `.dmg` and `.app.zip`), with SHA-256 checksums and build provenance attestations.
