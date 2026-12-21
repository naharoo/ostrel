"""The frames a responder writes to the node, which a write never waits for.

A node that stopped reading must not hold up the responder: its frames queue up to a bound, and a
queue that is full is a node that is left.
"""

from __future__ import annotations

import asyncio
from collections import deque
from typing import TYPE_CHECKING, Protocol

from ostrel.responder.ended import Closed, EndedBroken, EndSession, Stalled
from ostrel.responder.signal import Signal
from ostrel.transport import TransportError

if TYPE_CHECKING:
    from ostrel.gateway.v1 import gateway_pb2 as pb

CAPACITY = 256
"""How many frames the link holds that the connection has not taken yet."""

RESERVED = CAPACITY // 8
"""What of the room is kept for results, heartbeats and grants: a stream writes no frame into it."""


class Sink(Protocol):
    """The write side of the stream of a Session."""

    async def write(self, message: bytes, *, last: bool = False) -> None: ...

    async def end(self) -> None: ...

    def cancel(self) -> None: ...


class Link:
    """The queue of frames a writer task takes to the stream, in the order they were sent."""

    def __init__(self, sink: Sink) -> None:
        self._sink = sink
        self._queue: deque[bytes] = deque()
        self._closed = False
        self._pending = Signal()
        self._taken = Signal()
        self._task = asyncio.create_task(self._write())

    def send(self, frame: pb.SessionClientFrame) -> None:
        """Queues `frame`, or ends the session where the node stopped reading or hung up."""
        if self._closed:
            raise EndSession(EndedBroken(Closed()))
        if len(self._queue) >= CAPACITY:
            raise EndSession(EndedBroken(Stalled()))
        self._queue.append(frame.SerializeToString())
        self._pending.notify()

    def room(self) -> int:
        """How many frames may be queued before the link is full."""
        return CAPACITY - len(self._queue)

    def room_for_streams(self) -> int:
        """How many frames of a stream may be written now without crowding out the results,
        heartbeats and grants the Session also writes."""
        return max(self.room() - RESERVED, 0)

    async def more_room(self) -> None:
        """Returns once the connection has taken enough for more stream frames to be written."""
        while self.room() <= RESERVED:
            await self._taken.wait()

    async def close(self) -> None:
        """Writes what is queued and ends the write side of the stream."""
        self._closed = True
        self._pending.notify()
        await asyncio.wait({self._task})

    async def abort(self) -> None:
        """Gives up what is queued and cancels the stream."""
        self._closed = True
        self._task.cancel()
        await asyncio.wait({self._task})
        self._sink.cancel()

    async def _write(self) -> None:
        try:
            while True:
                while not self._queue:
                    if self._closed:
                        await self._sink.end()
                        return
                    await self._pending.wait()
                data = self._queue.popleft()
                self._taken.notify()
                await self._sink.write(data)
        except TransportError:
            self._closed = True
            self._queue.clear()
