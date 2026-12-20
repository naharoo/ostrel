"""A scripted node of a responder's Session: the frames it writes are moves the test makes."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

from ostrel.gateway.v1 import gateway_pb2 as pb
from support.aio import bounded

if TYPE_CHECKING:
    from support.peer import PeerConnection, PeerStream

SESSION_PATH = "/ostrel.gateway.v1.Gateway/Session"


async def until_half_closed(stream: PeerStream) -> None:
    """Returns once the client ended its side of `stream`.

    `PeerStream.half_closed` registers its wait a step after it reads the flag, so a half-close that
    lands in that step is never seen; this registers first.
    """
    while not stream._ended:
        woken: asyncio.Future[None] = asyncio.get_running_loop().create_future()
        stream._signal._waiters.append(woken)
        await bounded("the client to end its side", woken)


class SessionNode:
    """One `Session` a responder opened: its first frame read, and the means to answer it."""

    def __init__(self, stream: PeerStream, hello: pb.SessionClientFrame) -> None:
        self.stream = stream
        self.hello = hello

    @classmethod
    async def accept(cls, connection: PeerConnection) -> SessionNode:
        """Takes the next request of `connection`, which must be a Session, and reads its Hello."""
        stream = await connection.request()
        first = pb.SessionClientFrame.FromString(await stream.message())
        assert first.WhichOneof("frame") == "hello", first
        return cls(stream, first)

    @property
    def headers(self) -> dict[str, str]:
        return self.stream.headers

    async def next(self) -> pb.SessionClientFrame:
        """The next frame the responder wrote, waiting for it."""
        return pb.SessionClientFrame.FromString(await self.stream.message())

    async def next_of(self, kind: str) -> pb.SessionClientFrame:
        """The next frame, which must be of the kind named."""
        frame = await self.next()
        assert frame.WhichOneof("frame") == kind, f"wanted {kind}, got {frame}"
        return frame

    def send(self, frame: pb.SessionServerFrame) -> None:
        self.stream.respond()
        self.stream.send(frame.SerializeToString())

    def end(self, status: int = 0, message: str = "") -> None:
        self.stream.finish(status, message)

    async def half_closed(self) -> None:
        await until_half_closed(self.stream)
