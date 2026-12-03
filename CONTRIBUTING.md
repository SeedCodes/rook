# Contributing to Rook

Rook is a Rust CLI with Bash and Zsh integration. Use a stable Rust toolchain on Linux. Local Ollama is optional for development: automated tests use a temporary home and a mock endpoint.

1. Create a branch for your change.
2. For a CLI change, add or update a test that exercises the public command.
3. Run the following checks before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
shellcheck install.sh uninstall.sh .rook/rook.sh tests/shell-smoke.sh tests/install-smoke.sh
bash tests/shell-smoke.sh target/debug/rook
python3 tests/workbench-smoke.py target/debug/rook
bash tests/install-smoke.sh
```

In your pull request, describe the user-facing change, how you verified it, and whether it changes what data is stored or shared. Command suggestions must remain inert. Do not include real credentials, personal terminal history, or host-specific config in tests or bug reports.
