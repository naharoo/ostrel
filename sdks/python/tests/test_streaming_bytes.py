"""An item reaches the wire as the bytes it was serialized to when it was sent, once.

The node dedups stream items by their sequence number and the hash of the bytes it receives, so an
item written again as another serialization of the same message would be delivered twice.
"""

from __future__ import annotations

import asyncio
from typing import Any

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import CallFailed, OutcomeCode, RpcCode
from support import gateway as g
from support.aio import async_test, bounded
from support.peer import ScriptedPeer
from support.streams import chat_op, granted, granting, opened, upload_op, wire
from support.wired import Wired


class Drifting:
    """A message that serializes differently each time it is asked, as a lax encoder may."""

    def __init__(self, payload: bytes) -> None:
        self.payload = payload
        self.calls = 0

    def SerializeToString(self) -> bytes:  # noqa: N802
        self.calls += 1
        return wire(self.payload) + b"\x78" + bytes([self.calls])


def first_serialization(payload: bytes) -> bytes:
    return wire(payload) + b"\x78\x01"


def as_message(drifting: Drifting) -> Any:  # noqa: ANN401
    return drifting


@async_test
async def test_an_item_that_waits_for_credit_is_serialized_once_and_written_as_it_was() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(0, 0))
        drifting = Drifting(b"held")
        waiting = asyncio.ensure_future(stream.send(as_message(drifting)))

        opening.invocation.send(granted(1, 100))
        await bounded("the send", waiting)

        data = await opening.invocation.stream.message()
        frame = pb.InvokeClientFrame.FromString(data)
        assert frame.item.payload == first_serialization(b"held")
        assert drifting.calls == 1


@async_test
async def test_the_first_item_of_the_header_is_serialized_once_and_every_open_carries_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        drifting = Drifting(b"first")
        stream = wired.ostrel().stream_request(upload_op(), first=as_message(drifting))
        opening = asyncio.ensure_future(stream.open())
        node = await wired.node()
        refused = await node.invoke()
        refused.end(RpcCode.UNAUTHENTICATED.value, "expired")
        second = await node.invoke()
        second.accept()
        await bounded("the open", opening)

        assert refused.header.payload == second.header.payload == first_serialization(b"first")
        assert drifting.calls == 1


@async_test
async def test_a_stream_that_failed_to_open_serializes_no_item() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        drifting = Drifting(b"x")
        sending = asyncio.ensure_future(stream.send(as_message(drifting)))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(pb.REJECTED, executed=pb.NO))

        with pytest.raises(CallFailed) as first:
            await bounded("the failure", sending)
        with pytest.raises(CallFailed) as again:
            await bounded("the failure", stream.send(as_message(drifting)))

        assert first.value is again.value
        assert first.value.code is OutcomeCode.REJECTED
        assert drifting.calls == 0
