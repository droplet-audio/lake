#!/usr/bin/env python3
"""The file server of e2e-linux.sh: a folder over HTTP on localhost, plus two
kinds of bad connection a real update meets.

    e2e_server.py <folder> <port>

    /<file>          the file, as fast as it goes
    /slow/<file>     the file, spread evenly over E2E_SLOW_SECONDS (default 40):
                     a slow link that never stops
    /stall/<file>    the first megabyte, then silence: a connection that hangs

Requests are logged to stderr like `python3 -m http.server`.
"""

from __future__ import annotations

import os
import sys
import time
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

SLOW_SECONDS = float(os.environ.get("E2E_SLOW_SECONDS", "40"))
STALL_AFTER = 1 << 20
STALL_SECONDS = 600


class Handler(SimpleHTTPRequestHandler):
    def do_GET(self):  # noqa: N802 (the base class's name)
        path = self.path.split("?")[0]
        for prefix in ("/slow/", "/stall/"):
            if path.startswith(prefix):
                return self.shaped(prefix, Path(self.directory) / path[len(prefix):])
        return super().do_GET()

    def shaped(self, prefix: str, file: Path):
        if not file.is_file() or file.parent != Path(self.directory):
            self.send_error(404)
            return
        size = file.stat().st_size
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(size))
        self.end_headers()
        try:
            with file.open("rb") as f:
                if prefix == "/stall/":
                    self.wfile.write(f.read(STALL_AFTER))
                    self.wfile.flush()
                    time.sleep(STALL_SECONDS)
                    return
                pieces = 200
                step = max(1, -(-size // pieces))
                while chunk := f.read(step):
                    self.wfile.write(chunk)
                    self.wfile.flush()
                    time.sleep(SLOW_SECONDS / pieces)
        except (BrokenPipeError, ConnectionResetError):
            pass  # the client gave up, which is what the stall test waits for


def main() -> int:
    folder, port = sys.argv[1], int(sys.argv[2])
    server = ThreadingHTTPServer(("127.0.0.1", port), partial(Handler, directory=folder))
    server.daemon_threads = True
    server.serve_forever()
    return 0


if __name__ == "__main__":
    sys.exit(main())
