"""What the stream does with a connection that stops taking what the caller writes."""

from __future__ import annotations

import asyncio
from collections import deque
from typing import TYPE_CHECKING, Any

from ostrel.call import prepare
from ostrel.conversation import Accepted, AcceptedCall
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.streaming import ClientStream
from ostrel.transport import TransportError
from support import gateway as g
from support.aio import async_test, bounded
from support.streams import upload_op

if TYPE_CHECKING:
    from ostrel.conversation import StreamRead


class BrokenWriter:
    """A conversation whose frames are given, then silent, and whose writes fail."""

    def __init__(self, reads: list[StreamRead]) -> None:
        self._reads = deque(reads)
        self.attempts: list[pb.InvokeClientFrame] = []
        self.attempted = asyncio.Event()
        self.closed = False

    async def read_streaming(self) -> StreamRead:
        if self._reads:
            return self._reads.popleft()
        await asyncio.Event().wait()
        raise AssertionError

    async def write(self, frame: pb.InvokeClientFrame) -> None:
        self.attempts.append(frame)
        self.attempted.set()
        message = "the write failed"
        raise TransportError(message)

    async def aclose(self) -> None:
        self.closed = True


class GatewayOf:
    def __init__(self, conversation: BrokenWriter) -> None:
        self._conversation = conversation

    async def invoke_streaming(self, _header: pb.CallHeader) -> BrokenWriter:
        return self._conversation


def accepted() -> Accepted:
    return Accepted(
        AcceptedCall(
            call_id=g.CALL,
            deadline=g.DEADLINE,
            attached=False,
            deprecated=False,
            keepalive_interval=30.0,
            up_credits=3,
            up_credit_bytes=100,
        )
    )


@async_test
async def test_a_write_the_connection_refuses_ends_the_writer_and_closing_ends_the_stream() -> None:
    conversation = BrokenWriter([accepted()])
    gateway: Any = GatewayOf(conversation)
    stream = ClientStream(gateway, upload_op(), prepare(upload_op(), None, {}, 0.0))
    await bounded("the open", stream.open())

    await bounded("the send", stream.send(pb.Item(payload=b"one")))
    await bounded("the attempt", conversation.attempted.wait())
    await bounded("the send", stream.send(pb.Item(payload=b"two")))
    await bounded("the close", stream.aclose())

    assert [frame.WhichOneof("frame") for frame in conversation.attempts] == ["item"]
    assert conversation.closed
