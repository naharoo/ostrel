"""A scripted HTTP/1.1 endpoint: a token endpoint whose every answer is a move the test makes."""

from __future__ import annotations

import asyncio
import contextlib
from dataclasses import dataclass
from typing import TYPE_CHECKING

from support.aio import bounded

if TYPE_CHECKING:
    import ssl
    from collections.abc import AsyncIterator


@dataclass
class HttpRequest:
    """One request the client made, read whole, and the means to answer it."""

    method: str
    target: str
    headers: dict[str, str]
    body: bytes
    _writer: asyncio.StreamWriter

    def reply(self, raw: bytes) -> None:
        """Writes `raw` as it is and closes the connection."""
        self._writer.write(raw)
        self._writer.close()

    def answer(self, status: int, body: bytes = b"", *, reason: str = "OK") -> None:
        """Writes a complete response with a content length."""
        head = f"HTTP/1.1 {status} {reason}\r\ncontent-length: {len(body)}\r\n\r\n"
        self.reply(head.encode("ascii") + body)

    def close(self) -> None:
        """Closes the connection without a word."""
        self._writer.close()


class HttpPeer:
    """A listener whose requests a test takes one by one."""

    def __init__(self) -> None:
        self._requests: asyncio.Queue[HttpRequest] = asyncio.Queue()
        self.port = 0

    @classmethod
    @contextlib.asynccontextmanager
    async def listen(cls, tls: ssl.SSLContext | None = None) -> AsyncIterator[HttpPeer]:
        peer = cls()
        server = await asyncio.start_server(peer._accept, "127.0.0.1", 0, ssl=tls)
        peer.port = server.sockets[0].getsockname()[1]
        try:
            yield peer
        finally:
            server.close()
            await server.wait_closed()

    async def request(self) -> HttpRequest:
        """The next request, waiting for it."""
        return await bounded("a request of the client", self._requests.get())

    async def _accept(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            head = await reader.readuntil(b"\r\n\r\n")
        except (asyncio.IncompleteReadError, ConnectionError):
            writer.close()
            return
        lines = head.decode("latin-1").split("\r\n")
        method, target, _version = lines[0].split(" ")
        headers = {}
        for line in lines[1:]:
            if line:
                name, _, value = line.partition(":")
                headers[name.strip().lower()] = value.strip()
        body = await reader.readexactly(int(headers.get("content-length", "0")))
        self._requests.put_nowait(HttpRequest(method, target, headers, body, writer))
