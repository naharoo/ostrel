"""A call is answered when its response headers are there, which is when a gateway has taken it."""

from __future__ import annotations

import asyncio

import h2.errors
import pytest

from ostrel.timing import Time
from ostrel.transport import CallStream, Connection, NeverWritten, StreamBroken, Target
from support.aio import async_test, bounded
from support.manual_time import ManualTime
from support.peer import PeerConnection, PeerStream, ScriptedPeer

PATH = "/ostrel.gateway.v1.Gateway/Invoke"


async def written(peer: ScriptedPeer) -> tuple[CallStream, PeerStream, PeerConnection]:
    target = Target(peer.listening.host, peer.listening.port)
    connection = await bounded("the connection", Connection.open(target, time=Time(ManualTime())))
    node = await peer.connection()
    stream = await connection.open_stream(PATH)
    await stream.write(b"request")
    seen = await node.request()
    assert await seen.message() == b"request"
    return stream, seen, node


@async_test
async def test_a_call_whose_headers_have_not_come_is_not_answered_until_they_do() -> None:
    async with ScriptedPeer.listen() as peer:
        stream, seen, _node = await written(peer)
        waiting = asyncio.ensure_future(stream.until_response())
        assert stream.responded is False
        assert not waiting.done()
        seen.respond()
        await bounded("the headers", waiting)
        assert stream.responded is True


@async_test
async def test_a_call_that_is_answered_already_is_answered_again_at_once() -> None:
    async with ScriptedPeer.listen() as peer:
        stream, seen, _node = await written(peer)
        seen.respond()
        await bounded("the headers", stream.until_response())
        await bounded("the headers again", stream.until_response())


@async_test
async def test_a_call_a_gateway_refuses_with_a_status_alone_is_answered_with_that_status() -> None:
    async with ScriptedPeer.listen() as peer:
        stream, seen, _node = await written(peer)
        seen.finish(16, "no token")
        await bounded("the answer", stream.until_response())
        assert stream.responded is True
        assert await stream.read() is None
        assert stream.status is not None
        assert (stream.status.code, stream.status.message) == (16, "no token")


@async_test
async def test_a_call_whose_stream_the_peer_refuses_was_never_written() -> None:
    async with ScriptedPeer.listen() as peer:
        stream, seen, _node = await written(peer)
        seen.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        with pytest.raises(NeverWritten):
            await bounded("the refusal", stream.until_response())
        assert stream.responded is False


@async_test
async def test_a_call_whose_connection_is_lost_before_its_headers_is_broken() -> None:
    async with ScriptedPeer.listen() as peer:
        stream, _seen, node = await written(peer)
        node.abort()
        with pytest.raises(StreamBroken):
            await bounded("the loss", stream.until_response())
