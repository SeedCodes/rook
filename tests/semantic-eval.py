"""Manual real-model smoke evaluation against local Ollama or an OpenAI-compatible server."""
import argparse
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

CASES = [
    ("what i did previously", "Last 3 captured"),
    ("Walk me back through the trail that got me here.", "Last 3 captured"),
    ("Give me the play-by-play of my shell session.", "Last 3 captured"),
    ("Earlier, which things happened in this terminal?", "Last 3 captured"),
    ("recp my last few terminal actions please", "Last 3 captured"),
    ("Maine abhi terminal mein kya kiya?", "Last 3 captured"),
    ("¿Qué hice hace un momento en esta terminal?", "Last 3 captured"),
    ("What's the most recent thing I typed in the shell?", "Last 1 captured"),
    ("Where is this shell currently sitting?", "Rook's current directory"),
    ("Tell me exactly what that last listing printed.", "don't capture stdout"),
    ("Can you work out what just broke in this shell?", "Captured failure"),
    ("Which engine is handling this chat?", "Configured model"),
    ("Who am I chatting with here?", "I'm Rook"),
    ("How do I print the current directory on Linux?", "<cmd>pwd</cmd>"),
]

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("binary", type=Path)
parser.add_argument("--url", default="http://localhost:11434")
parser.add_argument("--model", default="gemma3:1b")
parser.add_argument("--compatible", action="store_true", help="URL includes /v1")
args = parser.parse_args()
binary = str(args.binary.resolve())

with tempfile.TemporaryDirectory() as home:
    env = dict(os.environ, ROOK_HOME=home, ROOK_SESSION="12", ROOK_CAPTURE_ACTIVE="1")
    env.pop("ROOK_PROFILE", None)

    def run(*command):
        return subprocess.run([binary, *command], env=env, capture_output=True, text=True, timeout=95)

    if args.compatible:
        assert run("providers", "add", "eval", "compatible", "--url", args.url, "--model", args.model).returncode == 0
        assert run("providers", "use", "eval").returncode == 0
    else:
        (Path(home) / "config.json").write_text(json.dumps({"model": args.model, "ollama_url": args.url}))

    for command, code, directory in [
        ("cd /tmp", "0", "/tmp"),
        ("ls missing-eval-fixture", "2", "/tmp"),
        ("ls", "0", "/tmp"),
    ]:
        assert run("capture", "--session", "12", "--exit-code", code, f"--cwd={directory}", "--", command).returncode == 0

    passed = 0
    for question, evidence in CASES:
        start = time.monotonic()
        reply = run("query", question)
        ok = reply.returncode == 0 and evidence in reply.stdout
        passed += ok
        print(f"{'PASS' if ok else 'FAIL'} {time.monotonic() - start:.2f}s {question}", flush=True)
        if not ok:
            print(f"  {reply.stdout or reply.stderr}".strip(), flush=True)
    print(f"{passed}/{len(CASES)} matched expected behavior.", flush=True)
    raise SystemExit(0 if passed == len(CASES) else 1)
