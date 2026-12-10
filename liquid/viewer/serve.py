#!/usr/bin/env python3
"""Serves index.html and the current drive record of a running contextd, read over its MCP socket.

  python3 liquid/viewer/serve.py <contextd's [mcp] socket> [--port 8077]

Only the standard library. Binds 127.0.0.1. Each /api/drive request calls get_current_drive_session
and get_captions over one MCP connection, reconnecting when contextd restarts.
"""

import argparse
import http.server
import json
import pathlib
import socket
import threading

HERE = pathlib.Path(__file__).resolve().parent


class Mcp:
    def __init__(self, path):
        self.path = path
        self.lock = threading.Lock()
        self.file = None
        self.next_id = 0

    def _connect(self):
        sock = socket.socket(socket.AF_UNIX)
        sock.settimeout(30)
        sock.connect(self.path)
        self.file = sock.makefile("rw", encoding="utf-8")
        self._request("initialize", {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "liquid-viewer", "version": "1"},
        })
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _send(self, message):
        self.file.write(json.dumps(message) + "\n")
        self.file.flush()

    def _request(self, method, params):
        self.next_id += 1
        self._send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        while True:
            line = self.file.readline()
            if not line:
                raise ConnectionError("contextd closed the connection")
            message = json.loads(line)
            if message.get("id") == self.next_id:
                if "error" in message:
                    raise RuntimeError(message["error"].get("message", "error"))
                return message["result"]

    def tool(self, name, arguments):
        with self.lock:
            for attempt in (1, 2):
                try:
                    if self.file is None:
                        self._connect()
                    result = self._request("tools/call", {"name": name, "arguments": arguments})
                    if result.get("isError"):
                        raise RuntimeError(json.dumps(result.get("content")))
                    return result.get("structuredContent")
                except (OSError, ConnectionError, ValueError):
                    self.file = None
                    if attempt == 2:
                        raise


def handler(mcp):
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path in ("/", "/index.html"):
                self._reply(200, "text/html; charset=utf-8", (HERE / "index.html").read_bytes())
            elif self.path == "/api/drive":
                try:
                    body = {
                        "current": mcp.tool("get_current_drive_session", {}),
                        "captions": mcp.tool("get_captions", {}),
                    }
                    self._reply(200, "application/json", json.dumps(body).encode())
                except Exception as error:
                    self._reply(503, "application/json", json.dumps({"error": str(error)}).encode())
            else:
                self._reply(404, "text/plain", b"not found")

        def _reply(self, status, kind, body):
            self.send_response(status)
            self.send_header("Content-Type", kind)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    return Handler


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("socket", help="the socket contextd's [mcp] section names")
    parser.add_argument("--port", type=int, default=8077)
    args = parser.parse_args()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", args.port), handler(Mcp(args.socket)))
    print(f"viewer on http://127.0.0.1:{args.port}/", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
