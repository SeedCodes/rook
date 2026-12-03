# Changelog
## Unreleased

- Route natural-language intents through a validated model response instead of matching recap phrases. Render actual shell facts in Rust and keep the captured log out of the model request.

- Route more natural terminal recap phrases to local evidence. Add F2 Activity, and handle identity and chat clearing without asking the model.

- Ground recent shell activity, model identity and Linux recipes in local data instead of generated guesses.
- Capture the directory after commands and test that recaps stay private when conversation continues with a model.

## 0.2.0

- Added the four-view terminal Workbench with command previews and explicit clipboard copy.
- Added named Ollama, Groq, and custom OpenAI-compatible profiles, secure key references, model selection, and connection checks.

- Rebuilt the CLI around inline chat, one-shot questions, and opt-in failure diagnosis.
- Added `doctor`, inspectable system context and history, and explicit data clearing.
- Removed execution of model-generated commands, terminal recording, shell injection, and automatic system scans.
- Made Ollama local by default; remote HTTPS endpoints require explicit opt-in.
- Simplified installation and protected existing configuration on upgrade.
- Added CLI and shell integration coverage that does not need a live model.

All notable changes to Rook will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- Rewrote the Rook backend from Python to Rust (`src/main.rs`)
- Switched install flow to build a local Rust binary with `cargo build --release`
- Updated shell integration to execute `~/.rook/rook` instead of `rook.py`
- Replaced Python-based CI checks with Rust formatting, clippy, and test jobs

## [0.1.0] - 2026-06-02

### Added
- Initial open source release
- System scanner — collects OS, packages, services, projects, dotfiles
- Local AI backend via [Ollama](https://ollama.com/) (no cloud, no API keys)
- Shell hooks (`preexec`/`precmd`) for command logging and error detection
- Terminal recording via `script` for full AI context
- `??` prefix for in-line queries
- `rook chat` opens a new terminal window with a multi-turn chat REPL
- `rook query` for single questions
- `rook scan` for rebuilding system context
- `rook config` for editing config in `$EDITOR`
- `rook status` for showing current state
- Web search augmentation (optional, via `googlesearch-python`)

### Components
- `rook.sh` — Shell plugin (273 lines, Bash + Zsh compatible)
- `rook.py` — Python backend (508 lines, Python 3.8+)
- `install.sh` — Installer with prerequisite checks
- `uninstall.sh` — Clean uninstaller

### Known Limitations
- Linux only (requires `gnome-terminal`)
- Small models like `gemma3:1b` may give poor reasoning — use `llama3.2:3b` or larger
- Recording stops when you `exit` the recorded session (run `rook on` again)

[0.1.0]: https://github.com/SeedCodes/rook/releases/tag/v0.1.0
