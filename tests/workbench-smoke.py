"""Exercise the real Workbench in a Linux pseudo-terminal, without a live model."""
import errno
import fcntl
import json
import os
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        assert self.path == "/v1/models"
        assert self.headers["Authorization"] == "Bearer test-key"
        self.respond({"data": [{"id": "demo"}, {"id": "replacement"}]})

    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        assert self.headers["Authorization"] == "Bearer test-key"
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert request["model"] == "replacement"
        question = request["messages"][-1]["content"]
        assert "cd /tmp" not in json.dumps(request)
        assert "/home/example" not in json.dumps(request)
        routes = {
            "who are you": {"kind": "identity"},
            "what i did previously": {"kind": "activity"},
            "What was the most recent thing I typed?": {"kind": "last"},
            "How does this tool work?": {"kind": "answer", "text": "Mock reply <cmd>pwd</cmd>"},
        }
        self.respond({"choices": [{"message": {"content": json.dumps(routes[question])}}]})


    def respond(self, value):
        data = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


with tempfile.TemporaryDirectory() as home, ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    env = dict(os.environ, ROOK_HOME=home, TERM="xterm-256color", ROOK_SMOKE_KEY="test-key")
    binary = str(Path(sys.argv[1]).resolve())
    env.update(ROOK_SESSION="17", ROOK_CAPTURE_ACTIVE="1")
    for command, directory in [
        ("cd ..", "/home/example/storage"),
        ("cd ..", "/home/example"),
        ("cd Desktop", "/home/example/Desktop"),
        ("ls", "/home/example/Desktop"),
        ("cd project", "/home/example/Desktop/project"),
        ("ls", "/home/example/Desktop/project"),
    ]:
        subprocess.run(
            [binary, "capture", "--session", "17", "--exit-code", "0",
             f"--cwd={directory}", "--", command], env=env, check=True
        )
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 100, 0, 0))
    child = subprocess.Popen([binary], stdin=slave, stdout=slave, stderr=slave, env=env)
    os.close(slave)
    buf = bytearray()

    def expect(value):
        deadline = time.monotonic() + 5
        while value not in buf and time.monotonic() < deadline:
            if select.select([master], [], [], 0.1)[0]:
                try:
                    buf.extend(os.read(master, 65536))
                except OSError as e:
                    if e.errno != errno.EIO:
                        raise
                    break
        assert value in buf, (value, buf[-4000:])
        buf.clear()

    def send(value):
        os.write(master, value)

    try:
        expect(b"WORKBENCH")
        send(b"\t")
        expect(b"No failure captured")
        send(b"\t")
        expect(b"No system snapshot")
        send(b"s")
        expect(b"Snapshot saved locally")
        send(b"\t")
        expect(b"MODEL PROVIDERS")
        send(b"a")
        expect(b"Add Compatible profile")
        url = f"http://127.0.0.1:{provider.server_port}/v1".encode()
        send(b"\tdemo\t" + url + b"\tROOK_SMOKE_KEY\r")
        expect(b"Profile saved")
        send(b"\x1b[B\r")
        expect(b"Switched to custom")
        send(b"t")
        expect(b"reachable and demo is listed")
        send(b"m")
        expect(b"Select a model")
        send(b"\x1b[B\r")
        expect(b"Model saved: replacement")
        send(b"\t")
        expect(b"Ask about Linux")
        send(b"/model\r")
        expect(b"Configured model: replacement")
        send(b"who are you\r")
        expect(b"I'm Rook")
        send(b"what i did previously\r")
        expect(b"Last 6 captured commands")
        send(b"What was the most recent thing I typed?\r")
        expect(b"Last 1 captured command")
        send(b"cls\r")
        expect(b"Conversation cleared")
        send(b"\x1bOQ")  # F2: Activity must be independent of phrasing.
        expect(b"Last 6 captured commands")
        send(b"How does this tool work?\r")
        expect(b"SUGGESTED COMMAND")
        send(b"\x19")
        expect(b"\x1b]52;c;cHdk\x07")
        send(b"\x03")
        expect(b"\x1b[?1049l")
        assert child.wait(timeout=5) == 0
        config = json.loads((Path(home) / "providers.json").read_text())
        assert config["active"] == "custom"
        assert config["entries"]["custom"]["key_env"] == "ROOK_SMOKE_KEY"
        assert "test-key" not in json.dumps(config)
        print("Workbench PTY smoke test passed (setup, model switch, chat, copy, and exit)")
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
        os.close(master)
