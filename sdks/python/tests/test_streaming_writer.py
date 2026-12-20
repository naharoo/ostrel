"""What the stream does with a connection that stops taking what the caller writes."""

from __future__ import annotations

import asyncio
from collections import deque
from typing import TYPE_CHECKING, Any

import pytest

from ostrel.call import prepare
from ostrel.conversation import Accepted, AcceptedCall, StreamFinal
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import Response
from ostrel.streaming import BidiStream, ClientStream
from ostrel.transport import TransportError
from support import gateway as g
from support.aio import async_test, bounded, eventually
from support.streams import chat_op, upload_op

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


class Finished(BrokenWriter):
    """A conversation that ends the call at once and records every write."""

    async def write(self, frame: pb.InvokeClientFrame) -> None:
        self.attempts.append(frame)


@async_test
async def test_a_sender_aborted_after_the_call_ended_writes_nothing() -> None:
    conversation = Finished([accepted(), StreamFinal(Response(b""))])
    gateway: Any = GatewayOf(conversation)
    stream = BidiStream(gateway, chat_op(), prepare(chat_op(), None, {}, 0.0))
    with pytest.raises(StopAsyncIteration):
        await bounded("the end", anext(stream))

    stream.abort()
    await bounded("the close", stream.aclose())

    assert conversation.attempts == []


class Held(BrokenWriter):
    """A conversation that holds a write and the end of the call until the test lets each go."""

    def __init__(self) -> None:
        super().__init__([])
        self.write_released = asyncio.Event()
        self.final_released = asyncio.Event()
        self._frames = deque([accepted()])

    async def read_streaming(self) -> StreamRead:
        if self._frames:
            return self._frames.popleft()
        await self.final_released.wait()
        return StreamFinal(Response(pb.Item(payload=b"done").SerializeToString()))

    async def write(self, frame: pb.InvokeClientFrame) -> None:
        self.attempts.append(frame)
        self.attempted.set()
        await self.write_released.wait()


def is_suspended_in_close(task: asyncio.Task[None]) -> bool:
    """Whether `task` is suspended inside `_Running.close`, which before the call ends can only be
    where it waits for the writer."""
    awaiting: Any = task.get_coro()
    while awaiting is not None:
        if getattr(awaiting, "cr_code", None) is None:
            return False
        if awaiting.cr_code.co_qualname == "_Running.close":
            return awaiting.cr_await is not None
        awaiting = awaiting.cr_await
    return False


@async_test
async def test_a_close_waiting_for_a_held_write_survives_the_call_ending() -> None:
    """Two actors: the closer, which waits for the writer to finish its write, and the reader,
    which cancels the writer when the call ends. The write is held until the test releases it,
    and the call is let end only once the closer is observed suspended in `close`, so the losing
    order is the only order there is."""
    conversation = Held()
    gateway: Any = GatewayOf(conversation)
    stream = ClientStream(gateway, upload_op(), prepare(upload_op(), None, {}, 0.0))
    await bounded("the open", stream.open())
    await bounded("the send", stream.send(pb.Item(payload=b"one")))
    await bounded("the attempt", conversation.attempted.wait())

    closing = asyncio.ensure_future(stream.aclose())
    await eventually("the close to wait for the writer", lambda: is_suspended_in_close(closing))
    conversation.final_released.set()

    await bounded("the close", closing)
    assert (await bounded("the response", stream.result())).payload == b"done"
