"""The connection layer owns its sockets and says, for every failed request, whether it was written.

A request is proven never written when the connection could not be made, when the request was never
handed to the socket, or when the peer reset its stream as refused. Everything else that goes wrong
after the first byte of a request left is unknown, and the layer says so. Each test holds the window
between the two open: the peer has read or has not read the request when the failure comes, and the
test decides which.
"""

from __future__ import annotations

import asyncio
import functools
import socket
from typing import TYPE_CHECKING, cast

import h2.errors
import h2.events
import pytest

from ostrel import waits
from ostrel.timing import Time
from ostrel.transport import (
    UNAVAILABLE,
    CallStream,
    ConnectFailed,
    Connection,
    MessageTooLarge,
    NeverWritten,
    StreamBroken,
    StreamCancelled,
    Target,
)
from support.aio import async_test, bounded
from support.manual_time import ManualTime
from support.peer import PeerConnection, ScriptedPeer, framed
from support.tls import contexts

if TYPE_CHECKING:
    from pathlib import Path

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
    # A socket bound and never listened on refuses connections on Linux, where every test runs;
    # other systems may accept them or leave the connect hanging.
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
    assert source.asleep(waits.CONNECT) == 1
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
        with pytest.raises(StreamBroken, match="node closed the connection") as raised:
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


class _DrainFails:
    """A writer whose drain fails once armed, as the socket of a connection the kernel broke."""

    def __init__(self, writer: asyncio.StreamWriter) -> None:
        self._writer = writer
        self.armed = False

    def __getattr__(self, name: str) -> object:
        return getattr(self._writer, name)

    async def drain(self) -> None:
        if self.armed:
            message = "the kernel gave the socket up"
            raise ConnectionResetError(message)
        await self._writer.drain()


@async_test
async def test_a_call_over_tls_negotiates_h2_and_names_the_https_scheme(tmp_path: Path) -> None:
    server, client = contexts(tmp_path)
    async with ScriptedPeer.listen(tls=server) as peer:
        target = Target(
            peer.listening.host, peer.listening.port, tls=client, server_name="localhost"
        )
        connection = await bounded(
            "the connection", Connection.open(target, time=Time(ManualTime()))
        )
        node = await peer.connection()
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        assert seen.headers[":scheme"] == "https"
        assert await seen.message() == b"request"
        seen.finish(0)
        assert await stream.read() is None
        await connection.aclose()


@async_test
async def test_a_certificate_the_client_does_not_trust_is_a_connection_never_made(
    tmp_path: Path,
) -> None:
    server, _client = contexts(tmp_path)
    (tmp_path / "other").mkdir()
    _other_server, stranger = contexts(tmp_path / "other")
    async with ScriptedPeer.listen(tls=server) as peer:
        target = Target(
            peer.listening.host, peer.listening.port, tls=stranger, server_name="localhost"
        )
        with pytest.raises(ConnectFailed):
            await bounded("the refusal", Connection.open(target, time=Time(ManualTime())))


@async_test
async def test_a_deadline_is_sent_as_the_grpc_timeout_in_milliseconds() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        await connection.open_stream(PATH, timeout_ms=1500)
        assert (await node.request()).headers["grpc-timeout"] == "1500m"
        await connection.aclose()


@async_test
async def test_a_call_cancelled_twice_or_after_its_status_resets_once_and_then_nothing() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        first = await connection.open_stream(PATH)
        await first.write(b"request")
        seen = await node.request()
        await seen.message()
        first.cancel()
        first.cancel()
        assert await seen.reset_by_client() == h2.errors.ErrorCodes.CANCEL
        second = await connection.open_stream(PATH)
        await second.write(b"request", last=True)
        finished = await node.request()
        finished.finish(0)
        assert await second.read() is None
        second.cancel()
        assert second.status is not None
        await connection.aclose()


@async_test
async def test_a_message_whose_body_comes_later_is_read_whole() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        whole = framed(b"payload")
        seen.send_raw(whole[:8])
        seen.send_raw(whole[8:])
        seen.finish(0)
        assert await stream.read() == b"payload"
        await connection.aclose()


@async_test
async def test_a_response_that_ends_inside_a_message_is_a_broken_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        seen.send_raw(framed(b"payload")[:8])
        seen.finish(0)
        with pytest.raises(StreamBroken, match="inside a message"):
            await stream.read()
        await connection.aclose()


@async_test
async def test_a_status_that_is_no_number_is_a_broken_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        seen._connection._h2.send_headers(
            seen._id,
            [(":status", "200"), ("grpc-status", "ok")],
            end_stream=True,
        )
        seen._connection._flush()
        with pytest.raises(StreamBroken, match="no number"):
            await stream.read()
        await connection.aclose()


@async_test
async def test_a_response_that_ends_with_no_status_at_all_is_a_broken_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        (await node.request()).end_without_status()
        with pytest.raises(StreamBroken, match="without a status"):
            await stream.read()
        await connection.aclose()


@async_test
async def test_a_call_that_failed_on_its_bytes_leaves_the_connection_to_the_others() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        failed = await connection.open_stream(PATH)
        await failed.write(b"request", last=True)
        seen = await node.request()
        seen.send_raw(b"\x01\x00\x00\x00\x01x")
        with pytest.raises(StreamBroken, match="compress"):
            await failed.read()
        assert await seen.reset_by_client() == h2.errors.ErrorCodes.CANCEL
        alive = await connection.open_stream(PATH)
        await alive.write(b"request", last=True)
        again = await node.request()
        again.finish(0)
        assert await alive.read() is None
        await connection.aclose()


@async_test
async def test_a_request_that_stopped_waiting_for_a_slot_is_never_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        node.advertise_max_concurrent_streams(1)
        first = await connection.open_stream(PATH)
        await first.write(b"first", last=True)
        seen = await node.request()
        await seen.message()
        seen.send(b"settings came before this")
        assert await first.read() == b"settings came before this"
        waiting = asyncio.ensure_future(connection.open_stream(PATH))
        await connection.until_queued(1)
        waiting.cancel()
        with pytest.raises(asyncio.CancelledError):
            await waiting
        seen.finish(0)
        assert await first.read() is None
        third = await connection.open_stream(PATH)
        await third.write(b"third", last=True)
        assert await (await node.request()).message() == b"third"
        assert node.unread_requests() == 0
        await connection.aclose()


@async_test
async def test_a_connection_that_ran_out_of_stream_ids_never_writes_the_call() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, _node = await connect(peer)
        connection._h2.highest_outbound_stream_id = 2**31 - 1
        with pytest.raises(NeverWritten, match="could not be opened"):
            await connection.open_stream(PATH)
        await connection.aclose()


@async_test
async def test_a_call_waiting_for_a_slot_that_finds_no_stream_id_is_never_written() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        node.advertise_max_concurrent_streams(1)
        first = await connection.open_stream(PATH)
        await first.write(b"first", last=True)
        seen = await node.request()
        await seen.message()
        seen.send(b"settings came before this")
        assert await first.read() == b"settings came before this"
        waiting = asyncio.ensure_future(connection.open_stream(PATH))
        await connection.until_queued(1)
        connection._h2.highest_outbound_stream_id = 2**31 - 1
        seen.finish(0)
        with pytest.raises(NeverWritten, match="could not be opened"):
            await bounded("the queued call to fail", waiting)
        await connection.aclose()


@async_test
async def test_a_message_written_after_the_call_was_cancelled_fails_with_the_cancellation() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, _node = await connect(peer)
        stream = await connection.open_stream(PATH)
        stream.cancel()
        with pytest.raises(StreamCancelled):
            await stream.write(b"late")
        await connection.aclose()


@async_test
async def test_a_message_written_after_the_peer_answered_is_dropped_without_error() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request")
        (await node.request()).finish(0)
        assert await stream.read() is None
        await stream.write(b"too late", last=True)
        await connection.aclose()


@async_test
async def test_a_message_written_on_a_lost_connection_is_a_broken_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request")
        await (await node.request()).message()
        await connection.aclose()
        with pytest.raises(StreamBroken):
            await stream.write(b"later")


@async_test
async def test_a_call_whose_side_was_ended_takes_no_more_messages() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        await (await node.request()).message()
        with pytest.raises(StreamBroken, match="could not be written"):
            await stream.write(b"again")
        await connection.aclose()


@async_test
async def test_a_socket_the_kernel_broke_while_writing_is_a_broken_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        wrappers: list[_DrainFails] = []

        async def opener(target: Target) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
            reader, writer = await asyncio.open_connection(target.host, target.port)
            wrappers.append(_DrainFails(writer))
            return reader, cast("asyncio.StreamWriter", wrappers[0])

        target = Target(peer.listening.host, peer.listening.port)
        connection = await bounded(
            "the connection", Connection.open(target, time=Time(ManualTime()), opener=opener)
        )
        await peer.connection()
        stream = await connection.open_stream(PATH)
        wrappers[0].armed = True
        with pytest.raises(StreamBroken, match="while writing"):
            await stream.write(b"request")
        wrappers[0].armed = False
        await connection.aclose()


@async_test
async def test_bytes_that_are_no_http2_end_the_connection_and_break_its_calls() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        await (await node.request()).message()
        node.garbage(b"\x00\x00\x01\x00\x00\x00\x00\x00\x00z")
        with pytest.raises(StreamBroken, match="connection failed"):
            await stream.read()
        await connection.until_lost()
        await connection.aclose()


@async_test
async def test_a_connection_the_peer_reset_breaks_its_calls() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        await (await node.request()).message()
        node.abort()
        with pytest.raises(StreamBroken) as raised:
            await stream.read()
        assert not isinstance(raised.value, NeverWritten)
        await connection.aclose()


async def _open_call(peer: ScriptedPeer) -> tuple[Connection, CallStream, PeerConnection]:
    connection, node = await connect(peer)
    stream = await connection.open_stream(PATH)
    await stream.write(b"request")
    await (await node.request()).message()
    return connection, stream, node


@async_test
async def test_what_arrives_for_a_call_that_already_ended_changes_nothing() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, stream, _node = await _open_call(peer)
        stream._fail(StreamBroken("first"))
        stream._data(framed(b"late"))
        stream._remote_ended()
        stream._reset_by_peer(int(h2.errors.ErrorCodes.REFUSED_STREAM))
        with pytest.raises(StreamBroken, match="first"):
            await stream.read()
        assert stream.status is None
        await connection.aclose()


@async_test
async def test_an_event_for_a_stream_the_connection_no_longer_holds_is_ignored() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, stream, _node = await _open_call(peer)
        held = connection._streams.pop(1)
        for kind in (
            h2.events.ResponseReceived,
            h2.events.TrailersReceived,
            functools.partial(h2.events.DataReceived, flow_controlled_length=0, data=b""),
            h2.events.StreamEnded,
            h2.events.StreamReset,
        ):
            connection._on_event(kind(stream_id=1))
        connection._streams[1] = held
        assert not stream._finished()


@async_test
async def test_calls_waiting_for_slots_start_one_by_one_as_slots_free() -> None:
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
        third = asyncio.ensure_future(connection.open_stream(PATH))
        await connection.until_queued(2)
        seen.finish(0)
        assert await first.read() is None
        second_stream = await bounded("the second call to open", second)
        assert not third.done()
        await second_stream.write(b"second", last=True)
        again = await node.request()
        assert await again.message() == b"second"
        again.finish(0)
        assert await second_stream.read() is None
        await bounded("the third call to open", third)
        await connection.aclose()


@async_test
async def test_a_reader_cancelled_while_it_waits_leaves_the_next_message_to_arrive() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connect(peer)
        stream = await connection.open_stream(PATH)
        await stream.write(b"request", last=True)
        seen = await node.request()
        reading = stream.read()
        # Stepping the coroutine by hand runs it to its first suspension, which is the moment its
        # waiter is registered; nothing is left to the order the event loop would run things in.
        waiter = cast("asyncio.Future[None]", reading.send(None))
        waiter.cancel()
        with pytest.raises(asyncio.CancelledError):
            reading.throw(asyncio.CancelledError)
        seen.send(b"after")
        assert await stream.read() == b"after"
        seen.finish(0)
        assert await stream.read() is None
        await connection.aclose()
