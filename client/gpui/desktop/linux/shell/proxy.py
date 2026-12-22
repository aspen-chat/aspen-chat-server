"""The way between the app and its deployment, which the check can cut and mend as a network drops
and comes back: a TCP relay on loopback the app signs in through. Cut, it closes every connection
through it and refuses new ones; mended, it takes them again on the same port."""

from __future__ import annotations

import contextlib
import socket
import threading
import time

# How much of a connection's bytes are moved at a time.
CHUNK = 64 * 1024


class Proxy:
    def __init__(self, target: tuple[str, int]):
        self.target = target
        self.lock = threading.Lock()
        self.open: set[socket.socket] = set()
        self.listener: socket.socket | None = None
        # When each connection through it began, by the monotonic clock, for the transcript.
        self.accepted: list[float] = []
        self.port = 0
        self.mend()

    @property
    def origin(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def mend(self) -> None:
        listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind(("127.0.0.1", self.port))
        listener.listen()
        self.port = listener.getsockname()[1]
        self.listener = listener
        threading.Thread(target=self._accept, args=(listener,), daemon=True).start()

    def cut(self) -> None:
        with self.lock:
            listener, self.listener = self.listener, None
            open_now, self.open = self.open, set()
        if listener is not None:
            # Wakes the thread waiting in `accept`, which then ends.
            with contextlib.suppress(OSError):
                listener.shutdown(socket.SHUT_RDWR)
            listener.close()
        for connection in open_now:
            with contextlib.suppress(OSError):
                connection.shutdown(socket.SHUT_RDWR)
            connection.close()

    def _accept(self, listener: socket.socket) -> None:
        while True:
            try:
                client, _ = listener.accept()
            except OSError:
                return
            try:
                server = socket.create_connection(self.target)
            except OSError:
                client.close()
                continue
            with self.lock:
                if self.listener is not listener:
                    client.close()
                    server.close()
                    return
                self.open |= {client, server}
                self.accepted.append(time.monotonic())
            for source, sink in ((client, server), (server, client)):
                threading.Thread(target=self._move, args=(source, sink), daemon=True).start()

    def _move(self, source: socket.socket, sink: socket.socket) -> None:
        """Moves bytes from `source` to `sink` until either closes, then closes both."""
        with contextlib.suppress(OSError):
            while data := source.recv(CHUNK):
                sink.sendall(data)
        for end in (source, sink):
            with contextlib.suppress(OSError):
                end.shutdown(socket.SHUT_RDWR)
            end.close()
            with self.lock:
                self.open.discard(end)
