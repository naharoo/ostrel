"""An rpc of the gateway over a connection: how it fails, said as the Rust SDK says it."""

from __future__ import annotations

import asyncio

import h2.errors
import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import RpcCode
from ostrel.rpc import RpcError, open_call, read_frame, unary_call
from ostrel.timing import Time
from ostrel.transport import Connection, Target
from support.aio import async_test, bounded
from support.manual_time import ManualTime
from support.peer import PeerConnection, ScriptedPeer

PATH = "/ostrel.gateway.v1.Gateway/GetCall"
METADATA = {"authorization": "Bearer t", "ostrel-sdk": "ostrel-python/0.1.0"}


async def connected(peer: ScriptedPeer) -> tuple[Connection, PeerConnection]:
    target = Target(peer.listening.host, peer.listening.port)
    connection = await bounded("the connection", Connection.open(target, time=Time(ManualTime())))
    return connection, await peer.connection()


@async_test
async def test_an_opened_call_has_written_its_first_message_and_got_its_headers() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(
            open_call(connection, PATH, pb.GetCallRequest(call_id="c"), METADATA)
        )
        seen = await node.request()
        assert pb.GetCallRequest.FromString(await seen.message()).call_id == "c"
        assert seen.headers[":path"] == PATH
        assert seen.headers["authorization"] == "Bearer t"
        assert not task.done()
        seen.respond()
        stream = await task
        assert stream.responded is True


@async_test
async def test_a_message_that_came_with_the_status_that_ended_the_call_is_read_first() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(open_call(connection, PATH, pb.GetCallRequest(), METADATA))
        seen = await node.request()
        await seen.message()
        seen.answer_in_one_write(pb.CallStatus(call_id="c").SerializeToString(), 14, "gone")
        stream = await bounded("the opened call", task)
        first = await read_frame(stream, pb.CallStatus)
        assert first is not None
        assert first.call_id == "c"
        assert await read_frame(stream, pb.CallStatus) is None
        assert stream.status is not None
        assert stream.status.code == RpcCode.UNAVAILABLE.value


@async_test
async def test_a_call_a_gateway_ends_with_a_status_before_anything_else_is_that_status() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(open_call(connection, PATH, pb.GetCallRequest(), METADATA))
        (await node.request()).finish(int(RpcCode.UNAUTHENTICATED.value), "bad token")
        with pytest.raises(RpcError) as raised:
            await bounded("the refusal", task)
        error = raised.value
        assert (error.code, error.message) == (RpcCode.UNAUTHENTICATED, "bad token")
        assert (error.never_written, error.from_transport) == (False, False)


@async_test
async def test_a_stream_the_peer_refuses_is_proven_never_written() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(open_call(connection, PATH, pb.GetCallRequest(), METADATA))
        (await node.request()).reset(h2.errors.ErrorCodes.REFUSED_STREAM)
        with pytest.raises(RpcError) as raised:
            await bounded("the refusal", task)
        assert (raised.value.code, raised.value.never_written) == (RpcCode.UNAVAILABLE, True)
        assert raised.value.from_transport is True


@async_test
async def test_a_connection_that_is_gone_before_the_call_is_opened_never_wrote_it() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        node.close()
        await connection.until_lost()
        with pytest.raises(RpcError) as raised:
            await bounded("the refusal", open_call(connection, PATH, pb.GetCallRequest(), METADATA))
        assert (raised.value.code, raised.value.never_written) == (RpcCode.UNAVAILABLE, True)
        assert raised.value.from_transport is True


@async_test
async def test_a_connection_lost_after_the_call_was_written_is_not_proven_unwritten() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(open_call(connection, PATH, pb.GetCallRequest(), METADATA))
        seen = await node.request()
        await seen.message()
        node.abort()
        with pytest.raises(RpcError) as raised:
            await bounded("the loss", task)
        assert (raised.value.code, raised.value.never_written) == (RpcCode.UNAVAILABLE, False)
        assert raised.value.from_transport is True


@async_test
async def test_a_unary_call_answers_the_message_the_gateway_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(
            unary_call(connection, PATH, pb.GetCallRequest(call_id="c"), pb.CallStatus, METADATA)
        )
        seen = await node.request()
        assert pb.GetCallRequest.FromString(await seen.message()).call_id == "c"
        await seen.half_closed()
        seen.send(pb.CallStatus(call_id="c", op="o").SerializeToString())
        seen.finish(0)
        assert await bounded("the answer", task) == pb.CallStatus(call_id="c", op="o")


@pytest.mark.parametrize(
    ("script", "code", "message"),
    [
        ("status", RpcCode.NOT_FOUND, "no such call"),
        ("silence", RpcCode.INTERNAL, "the call answered no message"),
        ("two", RpcCode.INTERNAL, "the call answered more than one message"),
        ("garbage", RpcCode.INTERNAL, "failed to decode Protobuf message: "),
    ],
)
@async_test
async def test_a_unary_call_that_does_not_answer_one_message_fails_with_what_it_did_answer(
    script: str, code: RpcCode, message: str
) -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(
            unary_call(connection, PATH, pb.GetCallRequest(), pb.CallStatus, METADATA)
        )
        seen = await node.request()
        one = pb.CallStatus(call_id="c").SerializeToString()
        if script == "status":
            seen.finish(code.value, message)
        elif script == "silence":
            seen.respond()
            seen.finish(0)
        elif script == "two":
            seen.send(one)
            seen.send(one)
            seen.finish(0)
        else:
            seen.send(b"\xff\xff\xff")
            seen.finish(0)
        with pytest.raises(RpcError) as raised:
            await bounded("the failure", task)
        assert raised.value.code is code
        assert raised.value.message.startswith(message)
        assert (raised.value.never_written, raised.value.from_transport) == (False, False)


@async_test
async def test_a_frame_is_read_and_the_end_of_the_stream_is_none() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(open_call(connection, PATH, pb.Keepalive(), METADATA))
        seen = await node.request()
        seen.send(pb.InvokeServerFrame(keepalive=pb.Keepalive()).SerializeToString())
        stream = await bounded("the call", task)
        frame = await read_frame(stream, pb.InvokeServerFrame)
        assert frame is not None
        assert frame.WhichOneof("frame") == "keepalive"
        seen.finish(0)
        assert await read_frame(stream, pb.InvokeServerFrame) is None
        assert stream.status is not None


@async_test
async def test_a_frame_that_does_not_decode_is_an_internal_failure_of_the_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(open_call(connection, PATH, pb.Keepalive(), METADATA))
        seen = await node.request()
        seen.send(b"\xff\xff\xff")
        stream = await bounded("the call", task)
        with pytest.raises(RpcError) as raised:
            await read_frame(stream, pb.InvokeServerFrame)
        assert raised.value.code is RpcCode.INTERNAL
        assert raised.value.message.startswith("failed to decode Protobuf message: ")
        assert raised.value.from_transport is False


@async_test
async def test_a_stream_that_breaks_is_a_failure_of_the_transport() -> None:
    async with ScriptedPeer.listen() as peer:
        connection, node = await connected(peer)
        task = asyncio.ensure_future(open_call(connection, PATH, pb.Keepalive(), METADATA))
        seen = await node.request()
        seen.respond()
        stream = await bounded("the call", task)
        node.abort()
        with pytest.raises(RpcError) as raised:
            await read_frame(stream, pb.InvokeServerFrame)
        assert (raised.value.code, raised.value.from_transport) == (RpcCode.UNAVAILABLE, True)


@async_test
async def test_a_message_over_the_limit_is_out_of_range_and_no_failure_of_the_transport() -> None:
    async with ScriptedPeer.listen() as peer:
        target = Target(peer.listening.host, peer.listening.port)
        connection = await bounded(
            "the connection", Connection.open(target, time=Time(ManualTime()), max_message=8)
        )
        node = await peer.connection()
        task = asyncio.ensure_future(open_call(connection, PATH, pb.Keepalive(), METADATA))
        seen = await node.request()
        seen.respond()
        stream = await bounded("the call", task)
        seen.send(b"x" * 64)
        with pytest.raises(RpcError) as raised:
            await read_frame(stream, pb.InvokeServerFrame)
        assert raised.value.code is RpcCode.OUT_OF_RANGE
        assert raised.value.from_transport is False
