"""A stream-request and a channel: the sender that writes items against a grant, and the end."""

from __future__ import annotations

import asyncio

import h2.errors
import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.ops import KeyField
from ostrel.outcome import (
    CallFailed,
    Executed,
    Interruption,
    OutcomeCode,
    ProtocolViolation,
    Response,
    ServerFrameKind,
    StreamBreak,
    Violation,
)
from ostrel.streaming import (
    DROPPED_SENDER,
    BidiStream,
    CallEnded,
    ItemTooLarge,
    SenderClosed,
    SendError,
    StreamClosedError,
)
from support import gateway as g
from support.aio import async_test, bounded
from support.ops import OutOfStockError, item_is_empty
from support.peer import ScriptedPeer
from support.streams import (
    Open,
    chat_op,
    declared,
    granted,
    granting,
    item,
    opened,
    sent_cancel,
    sent_credits,
    sent_half_close,
    sent_item,
    upload_op,
    watch_op,
    wire,
    written,
)
from support.wired import Wired


def message(payload: bytes = b"") -> pb.Item:
    return pb.Item(payload=payload)


@async_test
async def test_a_stream_request_opens_with_no_payload_when_it_has_no_first_item() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op(), timeout=7.0)
        opening = await opened(stream, wired)
        header = opening.invocation.header
        assert (header.op, header.type_name) == (
            "acme.orders.v1.Feed/Sync",
            "acme.orders.v1.OrderEvent",
        )
        assert not header.HasField("payload")
        assert header.timeout.seconds == 7
        assert opening.invocation.metadata["ostrel-capabilities"] == "streams"
        assert stream.call_id == g.CALL


@async_test
async def test_items_are_numbered_from_one_and_written_while_the_grant_covers_them() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(2, 100))

        await bounded("the send", stream.send(message(b"ab")))
        await bounded("the send", stream.send(message()))

        assert await written(opening.invocation) == sent_item(1, b"ab")
        assert await written(opening.invocation) == sent_item(2, b"")


@async_test
async def test_a_first_item_in_the_header_is_item_one_and_costs_one_item_of_the_grant() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op(), first=message(b"xyz"))
        opening = await opened(stream, wired, granting(2, 100))
        invocation = opening.invocation
        assert invocation.header.HasField("payload")
        assert invocation.header.payload == wire(b"xyz")

        await bounded("the send", stream.send(message(b"next")))
        await bounded("the close", stream.close())
        assert await written(invocation) == sent_item(2, b"next")
        assert await written(invocation) == sent_half_close(3)
        with pytest.raises(SenderClosed):
            await bounded("the refusal", stream.send(message(b"over")))

        credit_gone = wired.ostrel().stream_request(upload_op(), first=message(b"xyz"))
        held = await opened(credit_gone, wired, granting(1, 100), on=opening.node)
        waiting = asyncio.ensure_future(credit_gone.send(message(b"y")))
        held.invocation.send(granted(1, 100))
        await bounded("the send", waiting)
        assert await written(held.invocation) == sent_item(2, b"y")


@async_test
async def test_a_stream_request_whose_first_item_the_key_field_reads_is_checked() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        keyed = upload_op(
            at_least_once=True,
            keying="request",
            key_field=KeyField(path="payload", is_empty=item_is_empty),
        )
        with pytest.raises(CallFailed) as raised:
            wired.ostrel().stream_request(keyed, first=message())
        assert raised.value.interruption == Interruption.invalid_request(
            "the idempotency key field `payload` of `acme.orders.v1.Feed/Sync` is empty"
        )
        wired.ostrel().stream_request(keyed)
        assert wired.dials == 0


@async_test
async def test_a_send_waits_for_the_bytes_and_for_the_items_it_needs() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(3, 12))
        invocation = opening.invocation
        marker = len(wire(b"marker"))

        await bounded("the send", stream.send(message(b"123456")))
        waiting = asyncio.ensure_future(stream.send(message(b"abcdef")))
        invocation.send(granted(0, 1))
        invocation.send(item(b"marker", 1))
        assert await bounded("the marker", anext(stream)) == message(b"marker")
        invocation.send(granted(0, 3))
        await bounded("the send", waiting)

        assert await written(invocation) == sent_item(1, b"123456")
        assert await written(invocation) == sent_credits(1, marker)
        assert await written(invocation) == sent_item(2, b"abcdef")

        invocation.send(granted(0, 100))
        await bounded("the send", stream.send(message(b"x")))
        waiting = asyncio.ensure_future(stream.send(message(b"y")))
        invocation.send(item(b"again", 2))
        assert await bounded("the marker", anext(stream)) == message(b"again")
        invocation.send(granted(1, 0))
        await bounded("the send", waiting)

        assert await written(invocation) == sent_item(3, b"x")
        assert await written(invocation) == sent_credits(1, len(wire(b"again")))
        assert await written(invocation) == sent_item(4, b"y")


@async_test
async def test_the_bytes_of_a_first_item_in_the_header_are_spent_from_the_grant_too() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        first = message(b"123456")
        stream = wired.ostrel().channel(chat_op(), first=first)
        spent = len(first.SerializeToString())
        opening = await opened(stream, wired, granting(5, spent + 6))
        invocation = opening.invocation

        waiting = asyncio.ensure_future(stream.send(message(b"12345")))
        invocation.send(item(b"marker", 1))
        assert await bounded("the marker", anext(stream)) == message(b"marker")
        invocation.send(granted(0, 1))
        await bounded("the send", waiting)

        assert await written(invocation) == sent_credits(1, len(wire(b"marker")))
        assert await written(invocation) == sent_item(2, b"12345")


async def held_send(stream: BidiStream[pb.Item, pb.Item], opening: Open) -> asyncio.Future[None]:
    """A send that waits for credit, which a round trip of the stream proves it started to do:
    the send runs first, and what the node reads next is the grant of the item taken after it."""
    waiting = asyncio.ensure_future(stream.send(message(b"held")))
    opening.invocation.send(item(b"marker", 1))
    assert await bounded("the marker", anext(stream)) == message(b"marker")
    assert await written(opening.invocation) == sent_credits(1, len(wire(b"marker")))
    return waiting


@async_test
async def test_a_send_that_is_cancelled_while_it_waits_takes_neither_credit_nor_a_number() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(0, 0))
        waiting = await held_send(stream, opening)
        waiting.cancel()
        with pytest.raises(asyncio.CancelledError):
            await bounded("the cancelled send", waiting)

        opening.invocation.send(granted(1, 100))
        await bounded("the send", stream.send(message(b"kept")))

        assert await written(opening.invocation) == sent_item(1, b"kept")


@async_test
async def test_sends_of_one_stream_keep_the_order_they_were_made_in() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(0, 0))
        first = asyncio.ensure_future(stream.send(message(b"a")))
        second = asyncio.ensure_future(stream.send(message(b"b")))

        opening.invocation.send(granted(1, 100))
        await bounded("the first send", first)
        opening.invocation.send(granted(1, 100))
        await bounded("the second send", second)

        assert await written(opening.invocation) == sent_item(1, b"a")
        assert await written(opening.invocation) == sent_item(2, b"b")


@async_test
async def test_an_item_over_the_window_is_refused_and_takes_no_credit_or_number() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(5, 4))

        with pytest.raises(ItemTooLarge) as raised:
            await bounded("the refusal", stream.send(message(b"12345")))
        assert (raised.value.length, raised.value.window) == (7, 4)
        assert str(raised.value) == (
            "an item of 7 bytes is larger than the window of 4 bytes, so no grant can cover it"
        )
        assert isinstance(raised.value, SendError)
        exact = message(b"12")
        assert len(exact.SerializeToString()) == 4
        await bounded("the send", stream.send(exact))

        assert await written(opening.invocation) == sent_item(1, b"12")


@async_test
async def test_a_close_numbers_the_half_close_and_a_closed_sender_refuses() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        empty = wired.ostrel().stream_request(upload_op())
        opening = await opened(empty, wired, granting(4, 100))

        await bounded("the close", empty.close())

        assert await written(opening.invocation) == sent_half_close(1)
        with pytest.raises(SenderClosed) as raised:
            await bounded("the refusal", empty.close())
        assert str(raised.value) == "the sender was closed"


@async_test
async def test_the_half_close_follows_the_items_sent() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(4, 100))
        await bounded("the send", stream.send(message(b"a")))
        await bounded("the send", stream.send(message(b"b")))

        await bounded("the close", stream.close())

        assert await written(opening.invocation) == sent_item(1, b"a")
        assert await written(opening.invocation) == sent_item(2, b"b")
        assert await written(opening.invocation) == sent_half_close(3)


@async_test
async def test_a_close_waits_for_the_send_that_holds_the_credit_it_waits_for() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(0, 0))
        sending = asyncio.ensure_future(stream.send(message(b"a")))
        closing = asyncio.ensure_future(stream.close())

        opening.invocation.send(granted(1, 100))
        await bounded("the send", sending)
        await bounded("the close", closing)

        assert await written(opening.invocation) == sent_item(1, b"a")
        assert await written(opening.invocation) == sent_half_close(2)


@async_test
async def test_closing_a_stream_that_was_not_used_opens_it_and_half_closes() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        closing = asyncio.ensure_future(stream.close())
        node = await wired.node()
        invocation = await node.invoke()
        invocation.accept()
        await bounded("the close", closing)
        assert await written(invocation) == sent_half_close(1)


@async_test
async def test_an_aborted_sender_cancels_the_call_and_a_closed_one_does_not() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        aborted = wired.ostrel().stream_request(upload_op())
        opening = await opened(aborted, wired, granting(1, 10))

        aborted.abort()
        aborted.abort()
        await aborted.aclose()

        assert await written(opening.invocation) == sent_cancel(DROPPED_SENDER)
        assert await opening.invocation.stream.reset_by_client() is h2.errors.ErrorCodes.CANCEL
        assert opening.invocation.stream.unread() == 0

        closed = wired.ostrel().stream_request(upload_op())
        shut = await opened(closed, wired, granting(1, 10), on=opening.node)
        await bounded("the close", closed.close())
        closed.abort()
        await closed.aclose()
        assert await written(shut.invocation) == sent_half_close(1)
        await shut.invocation.stream.reset_by_client()
        assert shut.invocation.stream.unread() == 0


@async_test
async def test_an_aborted_sender_leaves_the_stream_to_read_how_the_call_ended() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(1, 10))

        stream.abort()
        assert await written(opening.invocation) == sent_cancel(DROPPED_SENDER)
        opening.invocation.send(item(b"late", 1))
        opening.invocation.send(g.final(pb.CANCELLED, executed=pb.YES))

        assert await bounded("the item", anext(stream)) == message(b"late")
        with pytest.raises(CallFailed) as raised:
            await bounded("the end", anext(stream))
        assert raised.value.code is OutcomeCode.CANCELLED
        with pytest.raises(SenderClosed):
            await bounded("the refusal", stream.send(message()))
        with pytest.raises(SenderClosed):
            await bounded("the refusal", stream.close())


@async_test
async def test_an_abort_wakes_a_send_that_waits_for_credit() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(0, 0))
        waiting = await held_send(stream, opening)

        stream.abort()

        with pytest.raises(SenderClosed):
            await bounded("the send", waiting)
        assert await written(opening.invocation) == sent_cancel(DROPPED_SENDER)


@async_test
async def test_a_stream_aborted_before_it_opened_never_opens() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        stream.abort()
        with pytest.raises(StreamClosedError):
            await bounded("the refusal", stream.open())
        assert wired.dials == 0


@async_test
async def test_a_send_after_the_end_fails_and_a_waiting_send_is_woken_by_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(0, 0))
        waiting = asyncio.ensure_future(stream.send(message(b"held")))

        opening.invocation.send(g.final(payload=wire(b"the response")))

        with pytest.raises(CallEnded) as raised:
            await bounded("the send", waiting)
        assert str(raised.value) == "the call has ended"
        assert await bounded("the response", stream.result()) == message(b"the response")
        with pytest.raises(CallEnded):
            await bounded("the refusal", stream.send(message()))
        with pytest.raises(CallEnded):
            await bounded("the refusal", stream.close())
        stream.abort()
        await stream.aclose()
        await opening.invocation.stream.reset_by_client()
        assert opening.invocation.stream.unread() == 0


@async_test
async def test_closing_the_stream_ends_the_response_and_wakes_a_waiting_send() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        await opened(stream, wired, granting(0, 0))
        waiting = asyncio.ensure_future(stream.send(message(b"held")))
        response = asyncio.ensure_future(stream.completion())

        await stream.aclose()

        with pytest.raises(SenderClosed):
            await bounded("the send", waiting)
        lost = await bounded("the response", response)
        assert isinstance(lost, CallFailed)
        assert lost.interruption == Interruption.stream_lost(StreamBreak.closed())


@async_test
async def test_the_response_of_a_stream_request_can_be_awaited_more_than_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)

        answered = wired.ostrel().stream_request(upload_op())
        opening = await opened(answered, wired, granting(1, 10))
        together = asyncio.gather(answered.completion(), answered.completion())
        opening.invocation.send(g.final(payload=wire(b"done")))

        first, second = await bounded("the two waits", together)
        assert first == second == Response(wire(b"done"))
        assert await bounded("a third wait", answered.completion()) == first
        assert await bounded("the result", answered.result()) == message(b"done")
        assert await bounded("the result again", answered.result()) == message(b"done")


@async_test
async def test_the_response_of_a_stream_request_is_what_the_call_ended_with() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)

        answered = wired.ostrel().stream_request(upload_op())
        opening = await opened(answered, wired, granting(1, 10))
        opening.invocation.send(g.final(payload=wire(b"done")))
        assert await bounded("the response", answered.completion()) == Response(wire(b"done"))
        assert await bounded("the response", answered.result()) == message(b"done")

        declining = wired.ostrel().stream_request(upload_op())
        opening = await opened(declining, wired, granting(1, 10), on=opening.node)
        opening.invocation.send(declared())
        with pytest.raises(OutOfStockError) as error:
            await bounded("the error", declining.result())
        assert error.value.payload == pb.Progress(percent=3)

        failing = wired.ostrel().stream_request(upload_op())
        opening = await opened(failing, wired, granting(1, 10), on=opening.node)
        opening.invocation.send(g.final(pb.RESPONDER_FAILED, executed=pb.YES))
        with pytest.raises(CallFailed) as failure:
            await bounded("the failure", failing.result())
        assert failure.value.code is OutcomeCode.RESPONDER_FAILED


@async_test
async def test_an_item_a_stream_request_is_sent_breaks_the_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(1, 10))
        opening.invocation.send(item(b"not for a stream-request"))

        with pytest.raises(CallFailed) as raised:
            await bounded("the response", stream.result())
        assert raised.value.interruption == Interruption.protocol(
            ProtocolViolation(Violation.UNEXPECTED_FRAME, ServerFrameKind.ITEM.value)
        )


@async_test
async def test_a_stream_request_that_breaks_ends_interrupted_and_is_never_recovered() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().stream_request(upload_op())
        opening = await opened(stream, wired, granting(1, 10))
        opening.invocation.respond()
        opening.invocation.end(0)

        with pytest.raises(CallFailed) as raised:
            await bounded("the response", stream.result())
        failure = raised.value
        assert (failure.code, failure.executed) == (
            OutcomeCode.STREAM_INTERRUPTED,
            Executed.UNKNOWN,
        )
        assert failure.interruption == Interruption.stream_lost(StreamBreak.closed())
        assert (wired.dials, opening.node.node.unread_requests()) == (1, 0)


@async_test
async def test_a_channel_reads_while_it_writes_and_a_closed_sender_does_not_end_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(2, 100))
        invocation = opening.invocation

        await bounded("the send", stream.send(message(b"up")))
        await bounded("the close", stream.close())
        invocation.send(item(b"down", 1))
        invocation.send(g.final())

        assert await bounded("the item", anext(stream)) == message(b"down")
        with pytest.raises(StopAsyncIteration):
            await bounded("the end", anext(stream))
        assert await written(invocation) == sent_item(1, b"up")
        assert await written(invocation) == sent_half_close(2)


@async_test
async def test_a_channel_grants_one_item_for_each_item_taken() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(2, 100))
        opening.invocation.send(item(b"abc", 1))

        assert await bounded("the item", anext(stream)) == message(b"abc")

        assert await written(opening.invocation) == sent_credits(1, len(wire(b"abc")))


@async_test
async def test_a_channel_that_breaks_ends_interrupted_for_the_reader_and_the_sender() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(0, 0))
        waiting = asyncio.ensure_future(stream.send(message(b"held")))
        opening.invocation.respond()
        opening.invocation.end(0)

        with pytest.raises(CallFailed) as raised:
            await bounded("the end", anext(stream))
        assert raised.value.interruption == Interruption.stream_lost(StreamBreak.closed())
        with pytest.raises(CallEnded):
            await bounded("the send", waiting)


@async_test
async def test_a_channel_closed_with_a_sender_not_closed_cancels_the_call() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        async with wired.ostrel().channel(chat_op()) as stream:
            opening = await opened(stream, wired, granting(1, 10))
        assert await written(opening.invocation) == sent_cancel(DROPPED_SENDER)
        assert await opening.invocation.stream.reset_by_client() is h2.errors.ErrorCodes.CANCEL


@async_test
async def test_a_channel_item_that_is_no_message_of_the_op_ends_the_channel() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(1, 10))
        opening.invocation.send(pb.InvokeServerFrame(item=pb.Item(seq=1, payload=b"\xff\xff\xff")))

        with pytest.raises(CallFailed) as raised:
            await bounded("the end", anext(stream))
        assert raised.value.detail_code == "INVALID_RESPONSE"
        assert raised.value.interruption is not None
        assert (
            raised.value.interruption.why is Interruption.unreadable_response("", Executed.YES).why
        )
        assert await written(opening.invocation) == sent_credits(1, 3)
        assert await written(opening.invocation) == sent_cancel(DROPPED_SENDER)


@async_test
async def test_a_send_on_a_stream_that_failed_to_open_raises_the_failure() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        sending = asyncio.ensure_future(stream.send(message()))
        invocation = await (await wired.node()).invoke()
        invocation.respond()
        invocation.send(g.final(pb.REJECTED, executed=pb.NO))

        with pytest.raises(CallFailed) as raised:
            await bounded("the failure", sending)
        assert raised.value.code is OutcomeCode.REJECTED


@async_test
async def test_an_op_of_another_pattern_is_refused() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        with pytest.raises(TypeError) as raised:
            wired.ostrel().stream_request(chat_op())  # type: ignore[arg-type]
        assert str(raised.value) == "stream_request takes a StreamRequestOp, not a ChannelOp"
        with pytest.raises(TypeError) as again:
            wired.ostrel().channel(watch_op())  # type: ignore[arg-type]
        assert str(again.value) == "channel takes a ChannelOp, not a RequestStreamOp"
        assert wired.dials == 0


@async_test
async def test_a_stream_request_and_a_channel_refuse_an_observer_and_a_bad_option() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        for make in (
            lambda **options: wired.ostrel().stream_request(upload_op(), **options),
            lambda **options: wired.ostrel().channel(chat_op(), **options),
        ):
            with pytest.raises(CallFailed) as observed:
                make(on_progress=print)
            assert observed.value.interruption == Interruption.invalid_request(
                "a streaming call takes no progress observer"
            )
            with pytest.raises(CallFailed) as timed:
                make(timeout=0.0)
            assert (timed.value.code, timed.value.executed) == (OutcomeCode.REJECTED, Executed.NO)
        assert wired.dials == 0


@async_test
async def test_an_item_taken_after_the_call_ended_sends_the_node_no_grant() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        stream = wired.ostrel().channel(chat_op())
        opening = await opened(stream, wired, granting(0, 0))
        invocation = opening.invocation
        waiting = asyncio.ensure_future(stream.send(message(b"held")))
        invocation.send(item(b"last", 1))
        invocation.send(g.final())

        with pytest.raises(CallEnded):
            await bounded("the end", waiting)
        assert await bounded("the item", anext(stream)) == message(b"last")
        await stream.aclose()

        await invocation.stream.reset_by_client()
        assert invocation.stream.unread() == 0
