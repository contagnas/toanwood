#!/usr/bin/env python3
"""Serve the built React UI for development or browser-only playback."""

import argparse
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class PreviewHandler(SimpleHTTPRequestHandler):
    def log_request(self, code="-", size="-"):
        path = self.path.partition("?")[0]
        self.log_message('"%s %s %s" %s %s', self.command, path, self.request_version, code, size)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", default="127.0.0.1", help="IPv4 bind address (default: 127.0.0.1)")
    parser.add_argument("--port", type=int, default=8080)
    args = parser.parse_args()
    public = Path(__file__).resolve().parents[1] / "bazel-bin" / "web" / "dist"
    if not (public / "index.html").is_file():
        parser.error("Build the React UI with bazel build //web:dist")
    handler = partial(PreviewHandler, directory=str(public))
    with ThreadingHTTPServer((args.host, args.port), handler) as server:
        local_host = "127.0.0.1" if args.host == "0.0.0.0" else args.host
        print(f"ToanWood is available at http://{local_host}:{server.server_port}/", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
