# Contributing to Rook

Thanks for your interest in contributing.

## Development Setup

1. **Fork and clone:**
   ```bash
   git clone https://github.com/SeedCodes/rook.git
   cd rook
   ```

2. **Install in development mode:**
   ```bash
   bash install.sh
   ```

3. **Run checks:**
   ```bash
   cargo fmt --all -- --check
   cargo clippy --all-targets -- -D warnings
   cargo test --all
   bash -n .rook/rook.sh
   bash -n install.sh
   bash -n uninstall.sh
   ```

## Project Structure

```
Rook/
├── src/main.rs            # Rust CLI backend (AI, scanner, chat)
├── .rook/
│   ├── rook.sh            # Shell plugin (hooks, recording)
│   └── config.json        # Default config
├── install.sh             # Installer
├── uninstall.sh           # Uninstaller
├── Cargo.toml
├── README.md
└── CHANGELOG.md
```

## Code Style

**Rust**:
- Keep functions focused and readable
- Run `cargo fmt`
- Keep `cargo clippy -- -D warnings` clean

**Shell** (`rook.sh`):
- Quote variables (`"$VAR"`)
- Keep syntax compatible with current script usage

## Pull Request Process

1. Create a branch.
2. Make changes.
3. Run all checks listed above.
4. Update `CHANGELOG.md` if needed.
5. Open a PR with a clear summary and testing notes.

## Reporting Bugs

Open an issue with:
- Rook version (`rook status`)
- OS and shell (`echo $OSTYPE; echo $SHELL`)
- Rust version (`rustc --version`)
- Ollama version and model (`ollama --version; ollama list`)
- Steps to reproduce
- Expected vs actual behavior
- Relevant logs from `~/.rook/` (redact sensitive info)

## Code of Conduct

This project follows the [Contributor Covenant](CODE_OF_CONDUCT.md).
