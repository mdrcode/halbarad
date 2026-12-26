#!/usr/bin/env python3
"""Minimal local Telnet/stream fixture for manual terminal harness checks.

Usage:
    python3 runbook/local_fixture.py [port]

Listens on 127.0.0.1:<port> (default 4000). Every line is echoed; `stream`
and `stream <count>` return the same short bulk response as the PTY tests.
"""

import os
import socket
import sys
import threading

HOST = "127.0.0.1"
PORT = int(sys.argv[1]) if len(sys.argv) > 1 else int(os.environ.get("FIXTURE_PORT", "4000"))
MAX_BULK_LINES = 100_000


def reply(line: str) -> str:
    line = line.strip()
    if line == "stream":
        return "Hello from the test connection.\r\nPartial tail stays live.\r\n"
    if line.startswith("stream "):
        try:
            requested = int(line.split(None, 1)[1])
        except ValueError:
            return "usage: stream [count]\r\n"
        if requested <= 0:
            return "usage: stream [count]\r\n"
        count = min(requested, MAX_BULK_LINES)
        response = "".join(
            f"stream {index:05} | bulk scroll test\r\n" for index in range(count)
        )
        suffix = " (capped)" if requested > count else ""
        return response + f"bulk stream: {count} lines{suffix}\r\n"
    return f"echo: {line}\r\n"


def handle(connection: socket.socket) -> None:
    state = "data"
    line = bytearray()
    with connection:
        while True:
            data = connection.recv(4096)
            if not data:
                return
            for byte in data:
                if state == "data":
                    if byte == 0xFF:
                        state = "iac"
                    elif byte == 0x0A:
                        if line and line[-1] == 0x0D:
                            line.pop()
                        text = line.decode("utf-8", "replace")
                        line.clear()
                        try:
                            connection.sendall(
                                reply(text).encode("utf-8") + b"\xff\xf9"
                            )
                        except OSError:
                            return
                    else:
                        line.append(byte)
                elif state == "iac":
                    if byte == 0xFF:
                        line.append(0xFF)
                        state = "data"
                    elif byte == 0xFA:
                        state = "subnegotiation"
                    elif 0xF1 <= byte <= 0xFE:
                        state = "negotiation"
                    else:
                        state = "data"
                elif state == "negotiation":
                    state = "data"
                elif state == "subnegotiation":
                    if byte == 0xFF:
                        state = "subnegotiation_iac"
                elif state == "subnegotiation_iac":
                    state = "data" if byte == 0xF0 else "subnegotiation"


def serve() -> None:
    with socket.socket() as listener:
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind((HOST, PORT))
        listener.listen()
        print(f"listening on {HOST}:{PORT}", flush=True)
        while True:
            connection, _ = listener.accept()
            threading.Thread(target=handle, args=(connection,), daemon=True).start()


if __name__ == "__main__":
    serve()
