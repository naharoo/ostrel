"""A request-stream a caller reads: what it opens with, the items it yields and how it ends."""

from __future__ import annotations

import asyncio

import h2.errors
import pytest

from ostrel import waits
from ostrel.call import CancelReasonError
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import RpcFailed
from ostrel.outcome import (
    CallFailed,
    CallState,
    Executed,
    Interruption,
    OutcomeCode,
    ProtocolViolation,
    RpcCode,
    ServerFrameKind,
    StreamBreak,
    Violation,
)
from ostrel.streaming import ServerStream, StreamClosedError, StreamNotOpenError
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import OP, OutOfStockError
from support.peer import ScriptedPeer
from support.streams import (
    REQUEST,
    declared,
    granted,
    item,
    opened,
    raw_item,
    sent_credits,
    upload_op,
    watch_op,
    wire,
    written,
)
from support.wired import Wired


async def next_item(stream: ServerStream[pb.Item]) -> pb.Item:
    return await bounded("an item", anext(stream))


async def ended_with(stream: ServerStream[pb.Item]) -> BaseException:
    with pytest.raises(Exception) as raised:  # noqa: PT011
        await bounded("the end of the stream", anext(stream))
    return raised.value


async def ended_clean(stream: ServerStream[pb.Item]) -> None:
    with pytest.raises(StopAsyncIteration):
        await bounded("the end of the stream", anext(stream))


@async_test
async def test_a_request_stream_opens_with_its_request_and_says_it_lists_streams() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST, timeout=5.5)
        opening = asyncio.ensure_future(stream.open())
        invocation = await (await wired.node()).invoke()
        header = invocation.header
        assert (header.op, header.payload, header.type_name) == (
            "acme.orders.v1.Feed/Watch",
            REQUEST.SerializeToString(),
            "acme.orders.v1.OrderEvent",
        )
        assert header.HasField("payload")
        assert header.descriptor_hash.startswith("sha256:")
        assert header.client_request_id != ""
        assert (header.timeout.seconds, header.timeout.nanos) == (5, 500_000_000)
        assert invocation.metadata["ostrel-capabilities"] == "streams"
        assert invocation.metadata["authorization"] == "Bearer tok-1"
        invocation.accept(g.CALL)
        assert await bounded("the call id", opening) == g.CALL
        assert stream.call_id == g.CALL


@async_test
async def test_a_stream_opens_on_its_first_use_and_not_when_it_is_made() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        await stream.aclose()
        assert (wired.dials, peer.connections_made()) == (0, 0)

        used = wired.ostrel().request_stream(watch_op(), REQUEST)
        reading = asyncio.ensure_future(anext(used))
        invocation = await (await wired.node()).invoke()
        invocation.accept()
        invocation.send(item(b"one"))
        assert await bounded("an item", reading) == pb.Item(payload=b"one")
        assert wired.dials == 1


@async_test
async def test_a_stream_that_is_not_open_has_no_call_id() -> None:
    async with ScriptedPeer.listen() as peer:
        stream = Wired(peer).ostrel().request_stream(watch_op(), REQUEST)
        with pytest.raises(StreamNotOpenError) as raised:
            _ = stream.call_id
        assert str(raised.value) == "the stream has no call yet: it opens on its first use"


@async_test
async def test_a_stream_closed_before_it_opened_never_opens() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        await stream.aclose()
        with pytest.raises(StreamClosedError) as raised:
            await bounded("the refusal", stream.open())
        assert str(raised.value) == "the stream was closed before it opened"
        await ended_clean(stream)
        assert wired.dials == 0


@async_test
async def test_a_stream_opened_twice_makes_one_call() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        first = asyncio.ensure_future(stream.open())
        second = asyncio.ensure_future(stream.open())
        node = await wired.node()
        invocation = await node.invoke()
        invocation.accept()
        assert await bounded("the call", first) == await bounded("the call", second) == g.CALL
        assert await stream.open() == g.CALL
        assert node.node.unread_requests() == 0


@async_test
async def test_a_request_stream_yields_its_items_in_order_and_ends_when_the_call_ends_ok() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(item(b"one", 1))
        opening.invocation.send(item(b"two", 2))
        opening.invocation.send(g.final())
        assert [x async for x in stream] == [pb.Item(payload=b"one"), pb.Item(payload=b"two")]
        await ended_clean(stream)


@async_test
async def test_an_item_grants_one_item_and_its_bytes_when_taken_and_not_before() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        invocation = opening.invocation
        invocation.send(item(b"abc", 1))
        invocation.send(item(b"", 2))
        invocation.send(item(b"never taken", 3))

        assert await next_item(stream) == pb.Item(payload=b"abc")
        assert await next_item(stream) == pb.Item(payload=b"")
        assert await written(invocation) == sent_credits(1, len(wire(b"abc")))
        assert await written(invocation) == sent_credits(1, len(wire(b"")))
        await stream.aclose()

        await invocation.stream.reset_by_client()
        assert invocation.stream.unread() == 0


@async_test
async def test_an_error_the_op_declares_ends_the_stream_once_and_it_stays_ended() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(item(b"one"))
        opening.invocation.send(declared())

        assert await next_item(stream) == pb.Item(payload=b"one")
        error = await ended_with(stream)
        assert isinstance(error, OutOfStockError)
        assert error.payload == pb.Progress(percent=3)
        assert error.retryable
        await ended_clean(stream)
        await ended_clean(stream)


@async_test
async def test_any_other_outcome_ends_the_stream_with_the_failure_the_node_decided() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(g.final(pb.CANCELLED, executed=pb.YES))

        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert (failure.code, failure.executed) == (OutcomeCode.CANCELLED, Executed.YES)
        assert failure.interruption is None
        await ended_clean(stream)


@async_test
async def test_an_ok_end_that_carries_a_payload_breaks_the_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(g.final(payload=b"a response nobody asked for"))

        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert failure.code is OutcomeCode.INTERNAL
        assert failure.interruption == Interruption.protocol(
            ProtocolViolation(Violation.PAYLOAD_ON_A_STREAM_END)
        )


@async_test
async def test_an_item_that_is_no_message_of_the_op_ends_the_stream_unreadable() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(raw_item(b"\xff\xff\xff"))

        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert (failure.code, failure.executed) == (OutcomeCode.INTERNAL, Executed.YES)
        assert failure.detail_code == "INVALID_RESPONSE"
        assert failure.interruption is not None
        assert failure.interruption.why is Interruption.unreadable_response("", Executed.YES).why
        assert failure.detail.startswith("the result the responder sent cannot be read: ")
        await ended_clean(stream)
        assert await opening.invocation.stream.reset_by_client() is h2.errors.ErrorCodes.CANCEL


BREAKS = {
    "closed": StreamBreak.closed(),
    "failed": StreamBreak.rpc(RpcCode.UNAVAILABLE, "the node went away"),
    "moved": StreamBreak.moved("DRAINING"),
}


@pytest.mark.parametrize("how", sorted(BREAKS))
@async_test
async def test_a_stream_that_breaks_ends_interrupted_once_and_is_never_recovered(how: str) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(item(b"one"))
        assert await next_item(stream) == pb.Item(payload=b"one")
        if how == "closed":
            opening.invocation.stream.end_without_status()
        elif how == "failed":
            opening.invocation.end(RpcCode.UNAVAILABLE.value, "the node went away")
        else:
            opening.invocation.send(g.moved("DRAINING"))

        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert (failure.code, failure.executed) == (
            OutcomeCode.STREAM_INTERRUPTED,
            Executed.UNKNOWN,
        )
        assert failure.interruption == Interruption.stream_lost(BREAKS[how])
        await ended_clean(stream)
        assert wired.dials == 1
        assert opening.node.node.unread_requests() == 0


@async_test
async def test_a_stream_that_falls_silent_ends_interrupted_after_three_missed_keepalives() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        await opened(stream, wired, g.accepted(keepalive=10.0))
        reading = asyncio.ensure_future(anext(stream))
        await wired.clock.until_asleep(waits.KEEPALIVE_SILENCE)
        wired.clock.advance(29.5)
        assert wired.clock.asleep(waits.KEEPALIVE_SILENCE) == 1
        wired.clock.advance(0.5)

        with pytest.raises(CallFailed) as raised:
            await bounded("the silence", reading)
        assert raised.value.interruption == Interruption.stream_lost(StreamBreak.silent(30))


UNEXPECTED = {
    "credits": (granted(1, 1), ServerFrameKind.CREDITS),
    "progress": (g.progress(5), ServerFrameKind.PROGRESS),
    "branch": (g.branch_frame("blue"), ServerFrameKind.BRANCH),
}


@pytest.mark.parametrize("frame", sorted(UNEXPECTED))
@async_test
async def test_a_frame_a_request_stream_is_never_sent_breaks_the_protocol(frame: str) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        sent, kind = UNEXPECTED[frame]
        opening.invocation.send(sent)

        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert failure.interruption == Interruption.protocol(
            ProtocolViolation(Violation.UNEXPECTED_FRAME, kind.value)
        )


@async_test
async def test_a_second_accepted_breaks_the_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(g.accepted())

        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert failure.interruption == Interruption.protocol(
            ProtocolViolation(Violation.ACCEPTED_TWICE)
        )


@async_test
async def test_a_stream_that_closes_before_it_was_accepted_is_unavailable_and_sent_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(
            watch_op(at_least_once=True, keying="header"), REQUEST, idempotency_key="k-1"
        )
        opening = asyncio.ensure_future(stream.open())
        node = await wired.node()
        invocation = await node.invoke()
        assert invocation.header.idempotency_key == "k-1"
        invocation.respond()
        invocation.end(0)

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        failure = raised.value
        assert (failure.code, failure.executed) == (OutcomeCode.UNAVAILABLE, Executed.UNKNOWN)
        assert failure.interruption == Interruption.before_accepted(StreamBreak.closed())
        with pytest.raises(CallFailed) as again:
            await bounded("the failure", stream.open())
        assert again.value is failure
        with pytest.raises(CallFailed) as read:
            await bounded("the failure", anext(stream))
        assert read.value is failure
        await ended_clean(stream)
        assert (wired.dials, node.node.unread_requests()) == (1, 0)


@async_test
async def test_a_streaming_call_the_rpc_refuses_ends_with_the_status_the_node_gave() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = asyncio.ensure_future(stream.open())
        node = await wired.node()
        invocation = await node.invoke()
        invocation.end(RpcCode.UNAVAILABLE.value, "draining")

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        assert raised.value.interruption == Interruption.before_accepted(
            StreamBreak.rpc(RpcCode.UNAVAILABLE, "draining")
        )
        assert node.node.unread_requests() == 0


@async_test
async def test_a_refusal_of_the_token_is_answered_with_a_renewed_token_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = asyncio.ensure_future(stream.open())
        node = await wired.node()
        first = await node.invoke()
        assert first.metadata["authorization"] == "Bearer tok-1"
        first.end(RpcCode.UNAUTHENTICATED.value, "expired")
        second = await node.invoke()
        assert second.metadata["authorization"] == "Bearer tok-2"
        second.end(RpcCode.UNAUTHENTICATED.value, "expired again")

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        assert raised.value.interruption == Interruption.before_accepted(
            StreamBreak.rpc(RpcCode.UNAUTHENTICATED, "expired again")
        )
        assert node.node.unread_requests() == 0


@async_test
async def test_a_stream_of_a_caller_with_no_token_is_rejected_and_never_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.failure = g.empty_assertion()
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", stream.open())
        failure = raised.value
        assert (failure.code, failure.executed) == (OutcomeCode.REJECTED, Executed.NO)
        assert failure.interruption is not None
        assert failure.interruption.is_unauthenticated
        assert wired.dials == 0


@async_test
async def test_a_node_that_rejects_the_call_at_admission_ends_it_with_its_outcome() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = asyncio.ensure_future(stream.open())
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(pb.REJECTED, executed=pb.NO))

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        failure = raised.value
        assert (failure.code, failure.executed) == (OutcomeCode.REJECTED, Executed.NO)
        assert failure.interruption is None


EARLY = {
    "item": (item(b"early"), ServerFrameKind.ITEM, Violation.BEFORE_ACCEPTED),
    "credits": (granted(1, 1), ServerFrameKind.CREDITS, Violation.BEFORE_ACCEPTED),
    "progress": (g.progress(1), ServerFrameKind.PROGRESS, Violation.UNEXPECTED_FRAME),
    "branch": (g.branch_frame("blue"), ServerFrameKind.BRANCH, Violation.UNEXPECTED_FRAME),
}


@pytest.mark.parametrize("frame", sorted(EARLY))
@async_test
async def test_a_frame_before_the_call_was_accepted_breaks_the_protocol(frame: str) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = asyncio.ensure_future(stream.open())
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        sent, kind, violation = EARLY[frame]
        invocation.send(sent)

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        assert raised.value.interruption == Interruption.protocol(
            ProtocolViolation(violation, kind.value)
        )


@pytest.mark.parametrize("ending", ["declared", "response"])
@async_test
async def test_an_end_that_is_no_failure_before_the_call_was_accepted_breaks_the_protocol(
    ending: str,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = asyncio.ensure_future(stream.open())
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(declared() if ending == "declared" else g.final())

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        assert raised.value.interruption == Interruption.protocol(
            ProtocolViolation(Violation.COMPLETED_BEFORE_ACCEPTED)
        )


@async_test
async def test_a_stream_that_moves_before_the_call_was_accepted_is_a_break_before_acceptance() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = asyncio.ensure_future(stream.open())
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.moved("DRAINING"))

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        assert raised.value.interruption == Interruption.before_accepted(
            StreamBreak.moved("DRAINING")
        )


@async_test
async def test_a_frame_with_no_content_breaks_the_protocol_of_a_stream_that_is_not_accepted() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = asyncio.ensure_future(stream.open())
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(pb.InvokeServerFrame())

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", opening)
        assert raised.value.interruption == Interruption.protocol(
            ProtocolViolation(Violation.EMPTY_FRAME)
        )


@async_test
async def test_a_stream_the_gateway_breaks_the_protocol_of_ends_with_the_violation() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)
        opening.invocation.send(pb.InvokeServerFrame())

        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert failure.interruption == Interruption.protocol(
            ProtocolViolation(Violation.EMPTY_FRAME)
        )


@async_test
async def test_cancelling_a_stream_asks_ostrel_to_stop_its_call_with_the_reason() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)

        cancelling = asyncio.ensure_future(stream.cancel("enough"))
        seen = await bounded("the request", opening.node.node.request())
        request = pb.CancelRequest.FromString(await seen.message())
        assert (request.WhichOneof("selector"), request.call_id, request.reason) == (
            "call_id",
            g.CALL,
            "enough",
        )
        seen.respond()
        status = pb.CallStatus(call_id=g.CALL, op=OP, state=pb.RUNNING, cancel_requested=True)
        seen.send(pb.CancelResponse(status=status).SerializeToString())
        seen.finish(0)
        snapshot = await bounded("the snapshot", cancelling)
        assert (snapshot.state, snapshot.cancel_requested) == (CallState.RUNNING, True)

        opening.invocation.send(g.final(pb.CANCELLED, executed=pb.YES))
        failure = await ended_with(stream)
        assert isinstance(failure, CallFailed)
        assert failure.code is OutcomeCode.CANCELLED


@async_test
async def test_a_cancel_reason_too_long_is_refused_before_anything_is_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)

        with pytest.raises(CancelReasonError):
            await bounded("the refusal", stream.cancel("x" * 257))
        cancelling = asyncio.ensure_future(stream.cancel("fine"))
        seen = await bounded("the request", opening.node.node.request())
        assert pb.CancelRequest.FromString(await seen.message()).reason == "fine"
        seen.finish(RpcCode.NOT_FOUND.value, "no call")
        with pytest.raises(RpcFailed) as refused:
            await bounded("the refusal", cancelling)
        assert refused.value.refusal == (RpcCode.NOT_FOUND, "no call")


@async_test
async def test_closing_a_stream_closes_the_call_stream_and_writes_no_detach_or_cancel() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().request_stream(watch_op(), REQUEST)
        opening = await opened(stream, wired)

        await stream.aclose()

        assert await opening.invocation.stream.reset_by_client() is h2.errors.ErrorCodes.CANCEL
        assert opening.invocation.stream.unread() == 0
        await ended_clean(stream)
        await stream.aclose()
        assert await stream.open() == g.CALL


@async_test
async def test_a_stream_used_as_a_context_is_closed_when_it_ends() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        async with wired.ostrel().request_stream(watch_op(), REQUEST) as stream:
            opening = await opened(stream, wired)
        assert await opening.invocation.stream.reset_by_client() is h2.errors.ErrorCodes.CANCEL


@async_test
async def test_a_streaming_call_no_one_can_make_is_refused_before_anything_is_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(CallFailed) as raised:
            wired.ostrel().request_stream(watch_op(), REQUEST, timeout=-1.0)
        assert (raised.value.code, raised.value.executed) == (OutcomeCode.REJECTED, Executed.NO)
        assert wired.dials == 0


@async_test
async def test_a_streaming_call_takes_no_progress_observer() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(CallFailed) as raised:
            wired.ostrel().request_stream(watch_op(), REQUEST, on_progress=print)
        failure = raised.value
        assert (failure.code, failure.executed) == (OutcomeCode.REJECTED, Executed.NO)
        assert failure.interruption == Interruption.invalid_request(
            "a streaming call takes no progress observer"
        )
        assert wired.dials == 0


@async_test
async def test_an_op_that_is_no_request_stream_is_refused() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(TypeError) as raised:
            wired.ostrel().request_stream(upload_op(), REQUEST)  # type: ignore[arg-type]
        assert str(raised.value) == "request_stream takes a RequestStreamOp, not a StreamRequestOp"
        assert wired.dials == 0
