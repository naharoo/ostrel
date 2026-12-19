"""The connection layer owns its sockets and says, for every failed request, whether it was written.

A request is proven never written when the connection could not be made, when the request was never
handed to the socket, or when the peer reset its stream as refused. Everything else that goes wrong
after the first byte of a request left is unknown, and the layer says so. Each test holds the window
between the two open: the peer has read or has not read the request when the failure comes, and the
test decides which.
"""

from __future__ import annotations

import asyncio
import socket

import h2.errors
import pytest
from ostrel.transport import (
    UNAVAILABLE,
    ConnectFailed,
    Connection,
    MessageTooLarge,
    NeverWritten,
    StreamBroken,
    StreamCancelled,
    Target,
)

from ostrel import waits
from ostrel.timing import Time
from support.aio import async_test, bounded
from support.manual_time import ManualTime
from support.peer import PeerConnection, ScriptedPeer, framed

PATH = "/ostrel.gateway.v1.Gateway/Invoke"


async def connect(
    peer: ScriptedPeer, time: Time | None = None
) -> tuple[Connection, PeerConnection]:
    target = Target(peer.listening.host, peer.listening.port)
    connection = await bounded(
        "the connection", Connection.open(target, time=time or Time(ManualTime()))
    )
    return connection, await peer.connection()


@async_test
async def test_a_unary_exchange_carries_the_headers_the_message_and_the_status() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH, metadata={"ostrel-sdk": "ostrel-python/0.1.0"})
        await stream.write(b"request", last=True)
        seen = await node.request()
        assert await seen.message() == b"request"
        await seen.half_closed()
        assert seen.headers[":path"] == PATH
        assert seen.headers[":method"] == "POST"
        assert seen.headers["content-type"] == "application/grpc"
        assert seen.headers["te"] == "trailers"
        assert seen.headers["ostrel-sdk"] == "ostrel-python/0.1.0"
        assert seen.headers[":authority"] == f"{peer.listening.host}:{peer.listening.port}"
        seen.send(b"response")
        seen.finish(0)
        assert await stream.read() == b"response"
        assert await stream.read() is None
        assert stream.status is not None
        assert stream.status.code == 0
        await connection.aclose()


@async_test
async def test_a_status_that_comes_alone_is_the_status_of_the_call_with_its_message_decoded() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        (await node.request()).finish(UNAVAILABLE, "no%20node%20of%20ours", detail="x")
        assert await stream.read() is None
        assert stream.status is not None
        assert (stream.status.code, stream.status.message) == (UNAVAILABLE, "no node of ours")
        assert stream.status.trailers["detail"] == "x"
        await connection.aclose()


@async_test
async def test_a_status_without_grpc_is_the_one_its_http_status_stands_for() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        (await node.request()).refuse_with_http_status(503)
        assert await stream.read() is None
        assert stream.status is not None
        assert stream.status.code == UNAVAILABLE
        await connection.aclose()


@async_test
async def test_a_response_that_ends_without_any_status_is_a_broken_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        seen.respond()
        seen.reset(h2.errors.ErrorCodes.NO_ERROR)
        with pytest.raises(StreamBroken):
            await stream.read()
        await connection.aclose()


@async_test
async def test_a_message_in_pieces_and_two_in_one_frame_are_each_read_whole() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        whole = framed(b"first")
        seen.send_raw(whole[:3])
        seen.send_raw(whole[3:] + framed(b"second") + framed(b"third")[:2])
        seen.send_raw(framed(b"third")[2:])
        seen.finish(0)
        assert [await stream.read(), await stream.read(), await stream.read()] == [
            b"first",
            b"second",
            b"third",
        ]
        assert await stream.read() is None
        await connection.aclose()


@async_test
async def test_a_compressed_message_is_refused_as_a_broken_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        (await node.request()).send_raw(b"\x01\x00\x00\x00\x01x")
        with pytest.raises(StreamBroken, match="compress"):
            await stream.read()
        await connection.aclose()


@async_test
async def test_a_message_over_the_limit_is_refused_before_it_is_buffered() -> None:
    async with ScriptedPeer.listen() as peer:
        target = Target(peer.listening.host, peer.listening.port)
        connection = await bounded(
            "the connection",
            Connection.open(target, time=Time(ManualTime()), max_message=8),
        )
        node = await peer.connection()
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        seen.send_raw(b"\x00\x00\x00\x00\x09")
        with pytest.raises(MessageTooLarge):
            await stream.read()
        assert await seen.reset_by_client() == h2.errors.ErrorCodes.CANCEL
        await connection.aclose()


@async_test
async def test_a_message_larger_than_the_flow_control_window_is_written_whole() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        payload = bytes(range(256)) * 1024
        writing = asyncio.ensure_future(stream.write(payload, last=True))
        seen = await node.request()
        assert await seen.message() == payload
        await bounded("the write to end", writing)
        await connection.aclose()


@async_test
async def test_a_cancelled_stream_resets_with_cancel_and_fails_its_reader() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request")
        seen = await node.request()
        await seen.message()
        stream.cancel()
        assert await seen.reset_by_client() == h2.errors.ErrorCodes.CANCEL
        with pytest.raises(StreamCancelled):
            await stream.read()
        await connection.aclose()


@async_test
async def test_a_connection_that_cannot_be_made_is_a_request_never_written() -> None:
    reserved = socket.socket()
    reserved.bind(("127.0.0.1", 0))
    try:
        target = Target("127.0.0.1", reserved.getsockname()[1])
        with pytest.raises(ConnectFailed) as raised:
            await bounded("the refusal", Connection.open(target, time=Time(ManualTime())))
        assert isinstance(raised.value, NeverWritten)
    finally:
        reserved.close()


@async_test
async def test_a_connect_that_outlasts_its_bound_is_a_request_never_written() -> None:
    source = ManualTime()
    never = asyncio.Event()

    async def opener(_target: Target) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
        await never.wait()
        raise AssertionError

    connecting = asyncio.ensure_future(
        Connection.open(Target("node", 1), time=Time(source), connect_timeout=10.0, opener=opener)
    )
    await source.until_asleep(waits.CONNECT)
    source.advance(9.9)
    assert not connecting.done()
    source.advance(0.1)
    with pytest.raises(ConnectFailed):
        await bounded("the connect to give up", connecting)


@async_test
async def test_a_stream_the_peer_refused_is_never_written_though_the_peer_read_it() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        await seen.message()
        seen.reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        with pytest.raises(NeverWritten):
            await stream.read()
        await connection.aclose()


@async_test
async def test_a_stream_reset_for_any_other_reason_proves_nothing() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        await seen.message()
        seen.reset(h2.errors.ErrorCodes.INTERNAL_ERROR)
        with pytest.raises(StreamBroken) as raised:
            await stream.read()
        assert not isinstance(raised.value, NeverWritten)
        await connection.aclose()


@async_test
async def test_a_connection_lost_after_the_peer_read_the_request_proves_nothing() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        await seen.message()
        node.close()
        with pytest.raises(StreamBroken) as raised:
            await stream.read()
        assert not isinstance(raised.value, NeverWritten)
        await connection.aclose()


@async_test
async def test_a_request_waiting_for_a_slot_is_never_written_when_the_connection_is_lost() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        node.advertise_max_concurrent_streams(1)
        first = await connection.open_stream(PATH)
        await first.write(b"first", last=True)
        seen = await node.request()
        await seen.message()
        seen.send(b"settings came before this")
        assert await first.read() == b"settings came before this"
        second = asyncio.ensure_future(connection.open_stream(PATH))
        await connection.until_queued(1)
        assert node.unread_requests() == 0
        node.close()
        with pytest.raises(NeverWritten):
            await bounded("the queued request to fail", second)
        with pytest.raises(StreamBroken) as raised:
            await first.read()
        assert not isinstance(raised.value, NeverWritten)
        await connection.aclose()


@async_test
async def test_a_request_waiting_for_a_stream_slot_is_written_once_the_slot_is_free() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        node.advertise_max_concurrent_streams(1)
        first = await connection.open_stream(PATH)
        await first.write(b"first", last=True)
        seen = await node.request()
        await seen.message()
        seen.send(b"settings came before this")
        assert await first.read() == b"settings came before this"
        second = asyncio.ensure_future(connection.open_stream(PATH))
        await connection.until_queued(1)
        assert node.unread_requests() == 0
        seen.finish(0)
        assert await first.read() is None
        stream = await bounded("the second request to open", second)
        await stream.write(b"second", last=True)
        assert await (await node.request()).message() == b"second"
        await connection.aclose()


@async_test
async def test_a_goaway_breaks_nothing_in_flight_and_makes_no_second_connection() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        flying = await connection.open_stream(PATH)
        await flying.write(b"request", last=True)
        seen = await node.request()
        await seen.message()
        node.goaway(last_stream_id=1)
        seen.send(b"goaway came before this")
        assert await flying.read() == b"goaway came before this"
        with pytest.raises(NeverWritten):
            await connection.open_stream(PATH)
        seen.finish(0)
        assert await flying.read() is None
        assert flying.status is not None
        assert flying.status.code == 0
        assert peer.connections_made() == 1
        await connection.aclose()


@async_test
async def test_a_request_opened_on_a_connection_already_lost_is_never_written() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        node.close()
        await connection.until_lost()
        with pytest.raises(NeverWritten):
            await connection.open_stream(PATH)
        await connection.aclose()


@async_test
async def test_closing_a_connection_breaks_the_streams_it_still_has() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request")
        await (await node.request()).message()
        await connection.aclose()
        with pytest.raises(StreamBroken):
            await stream.read()
        await node.until_closed()
