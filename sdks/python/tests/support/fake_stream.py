"""The stream of a Session that a test holds both ends of, to make what the transport does between
a node and a responder, and a node that stops reading or hangs up, happen when the test says."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING, cast

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.transport import Status, TransportError

if TYPE_CHECKING:
    from ostrel.transport import CallStream


class FakeStream:
    def __init__(self) -> None:
        self.status: Status | None = None
        self._incoming: asyncio.Queue[bytes | TransportError | None] = asyncio.Queue()
        self.written: list[pb.SessionClientFrame] = []
        self.attempted = 0
        self.failed_writes = 0
        self.readers = 0
        self.block_after: int | None = None
        self._gate = asyncio.Event()
        self.fail_writes = False
        self.cancelled = False
        self.ended = False

    def as_call_stream(self) -> CallStream:
        return cast("CallStream", self)

    def feed(self, frame: pb.SessionServerFrame) -> None:
        self._incoming.put_nowait(frame.SerializeToString())

    def end_with(self, status: Status) -> None:
        self.status = status
        self._incoming.put_nowait(None)

    def close_without_status(self) -> None:
        self._incoming.put_nowait(None)

    def fail_reads(self, failure: TransportError) -> None:
        self._incoming.put_nowait(failure)

    def release_writes(self) -> None:
        self.block_after = None
        self._gate.set()

    def kinds(self) -> list[str | None]:
        return [frame.WhichOneof("frame") for frame in self.written]

    async def read(self) -> bytes | None:
        self.readers += 1
        try:
            item = await self._incoming.get()
        finally:
            self.readers -= 1
        if isinstance(item, TransportError):
            raise item
        return item

    async def write(self, message: bytes, *, last: bool = False) -> None:  # noqa: ARG002
        self.attempted += 1
        if self.block_after is not None and self.attempted > self.block_after:
            await self._gate.wait()
        if self.fail_writes:
            self.failed_writes += 1
            reason = "the node stopped reading"
            raise TransportError(reason)
        self.written.append(pb.SessionClientFrame.FromString(message))

    async def end(self) -> None:
        self.ended = True

    def cancel(self) -> None:
        self.cancelled = True
