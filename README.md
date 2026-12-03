# Rook

**A local-first terminal workbench for Linux.** Ask a question, work through a problem in chat, or diagnose a command that failed in your shell. Rook suggests commands; it never runs them for you.

```text
$ rook query "How do I see which folders are using the most disk space?"
$ rook chat
$ rook on
$ git status
fatal: not a git repository (or any of the parent directories): .git
$ rook explain
$ rook off
```

## Get started

You'll need Linux, a current stable Rust toolchain, and [Ollama](https://ollama.com/download) to get model responses. You can also use Groq or an OpenAI-compatible endpoint without installing Ollama. Neither a desktop environment nor a specific terminal is required.

```sh
git clone https://github.com/SeedCodes/rook.git
cd rook
bash install.sh
source ~/.rook/rook.sh
ollama pull gemma3:1b
rook doctor
rook
rook query "How do I check free disk space?"
```

If `rook doctor` can't reach Ollama, start it with `ollama serve` in another terminal. The installer adds shell integration to existing `.bashrc` and `.zshrc` files, preserves existing configuration, and doesn't start capture or scan the machine. For an install without shell edits, use `bash install.sh --no-shell`; invoke `~/.rook/rook` directly. The binary's `--help` lists all standalone commands.

## Workbench

Run `rook` (or `rook workbench`) in an interactive terminal. Use **Tab** to switch between **Chat**, **Last failure**, **Context**, and **Setup**. The header shows the active profile, whether it is remote, and whether capture and context are enabled. Resize to use a narrow terminal. Press **Ctrl+Y** to request a clipboard copy of the first suggested command; it needs terminal OSC 52 support. No suggestion is executed.

## Choose a provider

In **Setup**, press **g** for Groq, **a** for a custom OpenAI-compatible endpoint, or **o** for another Ollama profile. Enter a name and model ID, select it with the arrows, and press **Enter** to activate it. Use **t** to test and **m** to choose from models the endpoint lists. Some custom endpoints do not offer a model list; their IDs can be entered directly when creating a profile.

For scripts and headless setups:

```sh
# Set GROQ_API_KEY in your shell first, using your normal secret manager.
rook providers add fast groq --model YOUR_GROQ_MODEL_ID
rook providers use fast
rook providers models
rook doctor
rook providers add custom compatible --url https://your-service.example/v1 --model YOUR_MODEL_ID --key-env CUSTOM_API_KEY
ROOK_PROFILE=custom rook query "How do I show the current Git branch?"
```

Profiles save only the name of the key's environment variable, not the key. Groq uses `GROQ_API_KEY` by default. Rook never switches from local to cloud on its own. Endpoint requests reuse the HTTP client, enforce timeouts and response limits, and do not follow redirects. In Workbench, provider calls run off the UI thread.

## Choose how much Rook sees

| Command | What it does |
| --- | --- |
| `rook query "…"` | Sends the question only. |
| `rook chat` | Opens chat where you already are. Use `/reset` or `/quit`; conversation history lives in memory. |
| `rook scan` | Saves OS, shell name, architecture, memory size, and scan time locally. |
| `rook context` | Shows the saved snapshot. Add `--context` to `query`, `chat`, or `explain` to include it. |
| `rook on` / `rook off` | Starts or stops command capture in the current Bash or Zsh shell. |
| `rook history` | Shows the most recent captured commands and exit codes from this shell. |
| `rook explain` | Sends the last failed command and exit code, not the rest of your history. Add `--send` to confirm sharing with a remote provider, or preview and send it in Workbench. |
| `rook clear --yes` | Clears saved snapshots and capture files for all Rook sessions, including known legacy files. |
| `rook status` / `rook doctor` | Check local settings and capture state / check provider connectivity and model availability. |
| `rook config` | Opens the configuration file in `VISUAL` or `EDITOR` (an executable name). |

Capture is off in every new shell. When enabled, it stores command text, exit status and resulting directories under `~/.rook/sessions/`, with a bounded file per shell. **Commands can contain secrets. Turn capture off before typing them.** Bash capture follows Bash history: commands omitted by shell history settings are not recorded. Stop capture in other terminals before clearing if you don't want new data recreated. Rook does not record terminal output, read dotfiles, or collect environment values.

The default Ollama endpoint is `http://localhost:11434`. Remote endpoints require HTTPS. If you customize the built-in Ollama profile to use a remote server, also set `"allow_remote": true` in `config.json`. Creating a named provider profile is its own explicit opt-in. A remote server receives your prompt and whatever context you explicitly include. Rook does not follow HTTP redirects or use proxy environment settings.

## Upgrading from 0.1

Re-run `bash install.sh` from the updated checkout, then open a fresh shell. Existing model and endpoint preferences are preserved; if your previous model is no longer installed, `rook doctor` tells you what to do. Old full-terminal logs and snapshots are not read by this version. To remove them, run `rook clear --yes`.

`rook chat` now opens inline. For quick questions, use `rask "…"` or `rook query "…"` instead of the old Enter-key hook. There is no shell injection, automatic command execution, or automatic system scan.

Use `bash uninstall.sh` to remove the executable and shell integration while keeping your data, or `bash uninstall.sh --purge` to remove configuration and captured data too.

## Development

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

The tests use a temporary home and a mock Ollama server. They never need a model download. The shell smoke test covers Bash and Zsh when installed.

[Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [MIT license](LICENSE)

## Grounded answers and offline help

From the shell where you ran `rook on`, ask **“What did I just do?”** or use **F2** in Workbench or **`/activity`** in chat. For natural-language requests, the configured model identifies the intent and Rook builds the answer locally from the shell record. F2 and explicit slash commands work without a model or network. It reports command text, exit status, and the directory after the command; it does not record stdout or stderr and cannot prove what a command changed. Bash capture still follows Bash history settings. Old records lack directory fields, and a shell with no capture can't be reconstructed. `rook history` shows a longer local recap.

- `/clear` (also `cls` in chat) resets the conversation without deleting captured activity.
- `/identity` explains what Rook is; `/output` explains why uncaptured terminal output is unavailable.
- `/model` reports the configured model and provider without asking the model to identify itself.
- `/cwd` reads Rook's current directory.
- `/triage` previews the last captured failure, gives the usual shell meaning of its exit code when applicable, and points out missing evidence. It does not run anything or call a model.
- `/linux` lists built-in Linux recipes. Try `/linux service logs` or `/linux package info` even with no provider connected.
- Broader questions can get up to three matching Linux reference excerpts in their model requests. The bundled references describe commands, never your machine's state.

Natural-language chat and query expect a structured reply from the configured model. The model receives the question, not the shell log, and can only select a predefined local read for shell facts. Rook asks for clarification if the model selects an uncertain route or sends malformed JSON. Model advice is not verified shell evidence. Local activity answers are not added to the conversation sent to a provider. To share one failed command and its exit code, use the dedicated **Last failure** preview or `rook explain`. Commands remain suggestions. Coverage of the bundled recipes is tested, but this isn't a claim that a small model matches a larger model on arbitrary Linux tasks.


Optional real-model routing check (uses synthetic shell activity in a temporary home):

```sh
python3 tests/semantic-eval.py target/debug/rook --model gemma3:1b
```

Use `--compatible --url http://127.0.0.1:PORT/v1 --model MODEL` for a local OpenAI-compatible test server.
