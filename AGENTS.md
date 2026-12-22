# Working on Evolutio

Read `docs/DESIGN.md` (what it is and how it feels) and `docs/ARCHITECTURE.md` (contracts) first. Both are binding.

- Toolchain: `mise exec -- cargo ...` from the repo root (Rust pinned in `mise.toml`). No Node or npm is needed to build or run.
- Checks before a commit: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Use plain language in the interface, docs, comments and commit messages. The interface never shows a file name, stack trace or vendor default to a player unless they open details.
- Keep the kernel small enough for an AI to read in full: prefer clear modules under 500 lines to abstraction, with few dependencies.
- Nothing about any person, machine or local path goes in the repo. No secrets, not even in tests: use obvious fakes.
- Commits: present tense, one concern each. Never push, tag or release. The driver does that.
- No provider is favoured in code, order or wording.
- Tests that need a mind use a scripted `command` mind or a local fake server, never a paid service.
