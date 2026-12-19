from __future__ import annotations

import asyncio
import logging
import weakref
from typing import TYPE_CHECKING, cast

import pytest
from google.protobuf.message import DecodeError

from ostrel.outcome import OutcomeCode
from ostrel.responder.cancelled import Gone, SessionLost, StreamEnded
from ostrel.responder.pattern import StreamKind
from ostrel.responder.stream import (
    Incoming,
    IncomingError,
    IncomingFault,
    ItemSendError,
    OutboundCredits,
    OutboundItem,
    Sender,
    SendFault,
)
from support.aio import async_test, bounded, eventually
from support.stream_kit import opened

if TYPE_CHECKING:
    from ostrel.responder.stream import RawIncoming


def item(seq: int, payload: bytes) -> OutboundItem:
    return OutboundItem(seq, payload)


async def text(incoming: RawIncoming) -> str | None:
    read = await incoming.next()
    return None if read is None else read.decode()


async def failure(incoming: RawIncoming) -> IncomingError:
    with pytest.raises(IncomingError) as caught:
        await incoming.next()
    return caught.value


# ---- the caller's items


@async_test
async def test_the_first_item_the_invocation_carried_is_read_before_the_items_after_it() -> None:
    ends = opened(StreamKind.STREAM_REQUEST, b"one")
    incoming = ends.incoming()
    ends.port.item(2, b"two")
    ends.port.item(3, b"three")
    ends.port.half_close(4)

    assert [await text(incoming) for _ in range(5)] == ["one", "two", "three", None, None]


@async_test
async def test_without_a_carried_item_the_items_are_numbered_from_one() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    incoming = ends.incoming()
    ends.port.item(1, b"a")
    ends.port.half_close(2)

    assert [await text(incoming) for _ in range(2)] == ["a", None]


@async_test
async def test_a_caller_that_sent_nothing_and_half_closed_ends_the_stream_empty() -> None:
    ends = opened(StreamKind.STREAM_REQUEST)
    incoming = ends.incoming()
    ends.port.half_close(1)

    assert await text(incoming) is None


@async_test
async def test_taking_an_item_grants_one_item_and_its_bytes_and_receiving_it_grants_nothing() -> (
    None
):
    ends = opened(StreamKind.STREAM_REQUEST, b"abc")
    incoming = ends.incoming()
    ends.port.item(2, b"")
    ends.port.item(3, b"never taken")
    assert ends.port.take_outbound(10) == []

    assert await text(incoming) == "abc"
    assert await text(incoming) == ""

    assert ends.port.take_outbound(10) == [OutboundCredits(2, 3)]
    assert ends.port.take_outbound(10) == []


@async_test
async def test_taking_an_item_wakes_the_session_that_writes_the_grant() -> None:
    ends = opened(StreamKind.STREAM_REQUEST, b"abc")
    incoming = ends.incoming()
    assert ends.wake.is_notified() is False

    assert await text(incoming) == "abc"

    assert ends.wake.is_notified() is True


@async_test
async def test_a_read_waits_for_an_item_and_is_woken_by_it() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    reading = asyncio.ensure_future(text(ends.incoming()))
    await eventually("the read to wait", lambda: ends.port.waiting == 1)
    assert not reading.done()

    ends.port.item(1, b"late")

    assert await bounded("the item", reading) == "late"
    assert ends.port.waiting == 0


@async_test
async def test_a_read_waits_for_the_half_close_and_is_woken_by_it() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    reading = asyncio.ensure_future(text(ends.incoming()))
    await eventually("the read to wait", lambda: ends.port.waiting == 1)

    ends.port.half_close(1)

    assert await bounded("the end", reading) is None


@pytest.mark.parametrize(
    ("what", "fault", "expected", "got"),
    [
        ("gap", IncomingFault.OUT_OF_ORDER, 2, 3),
        ("repeat", IncomingFault.OUT_OF_ORDER, 2, 1),
        ("after", IncomingFault.ITEM_AFTER_HALF_CLOSE, None, None),
        ("marker", IncomingFault.OUT_OF_ORDER, 2, 5),
    ],
)
@async_test
async def test_a_gap_a_repeat_and_an_item_after_the_half_close_end_the_items_with_an_error_once(
    what: str, fault: IncomingFault, expected: int | None, got: int | None
) -> None:
    ends = opened(StreamKind.STREAM_REQUEST, b"one")
    incoming = ends.incoming()
    if what == "gap":
        ends.port.item(3, b"x")
    elif what == "repeat":
        ends.port.item(1, b"x")
    elif what == "after":
        ends.port.half_close(2)
        ends.port.item(2, b"x")
    else:
        ends.port.half_close(5)

    assert await text(incoming) == "one"
    error = await failure(incoming)
    assert error.fault is fault
    assert (error.expected, error.got) == (expected, got)
    assert await text(incoming) is None
    assert ends.port.take_outbound(10) == [OutboundCredits(1, 3)]


def test_what_a_violation_of_the_items_says() -> None:
    gap = IncomingError(IncomingFault.OUT_OF_ORDER, expected=2, got=3)
    assert str(gap) == "the caller's item 3 came where item 2 was due"
    assert str(IncomingError(IncomingFault.ITEM_AFTER_HALF_CLOSE)) == (
        "the caller sent an item after it half-closed"
    )
    assert str(IncomingError(IncomingFault.UNDECODABLE, description="bad")) == (
        "an item of the caller does not decode: bad"
    )
    assert str(IncomingError(IncomingFault.STOPPED, cancelled=Gone())) == (
        "the attempt has ended on the node"
    )


@async_test
async def test_a_half_close_repeated_with_its_own_number_changes_nothing() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    incoming = ends.incoming()
    ends.port.item(1, b"a")
    ends.port.half_close(2)
    ends.port.half_close(2)

    assert [await text(incoming) for _ in range(2)] == ["a", None]


@async_test
async def test_a_stopped_attempt_reads_the_reason_once_drops_the_items_it_held_and_ends() -> None:
    ends = opened(StreamKind.STREAM_REQUEST, b"held")
    incoming = ends.incoming()
    ends.stop_with(Gone())

    error = await failure(incoming)
    assert (error.fault, error.cancelled) == (IncomingFault.STOPPED, Gone())
    assert await text(incoming) is None
    assert ends.port.take_outbound(10) == []


@async_test
async def test_a_read_that_waits_is_woken_by_the_stop() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    reading = asyncio.ensure_future(failure(ends.incoming()))
    await eventually("the read to wait", lambda: ends.port.waiting == 1)

    ends.stop_with(SessionLost())

    error = await bounded("the stop", reading)
    assert (error.fault, error.cancelled) == (IncomingFault.STOPPED, SessionLost())


def undecodable(raw: bytes) -> str:
    if raw == b"\xff\xfe":
        message = "invalid text"
        raise DecodeError(message)
    return raw.decode()


@async_test
async def test_an_item_that_does_not_decode_is_one_error_and_the_items_after_it_are_read() -> None:
    ends = opened(StreamKind.CHANNEL, None, 4, 100)
    typed = Incoming(ends.incoming(), undecodable)
    ends.port.item(1, b"\xff\xfe")
    ends.port.item(2, b"fine")
    ends.port.half_close(3)

    with pytest.raises(IncomingError) as caught:
        await typed.next()
    assert caught.value.fault is IncomingFault.UNDECODABLE
    assert caught.value.description == "invalid text"
    assert await typed.next() == "fine"
    assert await typed.next() is None
    assert ends.port.take_outbound(10) == [OutboundCredits(2, 6)]


@async_test
async def test_a_request_stream_has_no_items_from_its_caller_so_one_that_arrives_is_ignored(
    caplog: pytest.LogCaptureFixture,
) -> None:
    ends = opened(StreamKind.REQUEST_STREAM, None, 1, 1)
    with caplog.at_level(logging.DEBUG, logger="ostrel.responder"):
        ends.port.item(1, b"x")
        ends.port.half_close(1)
    reading = asyncio.ensure_future(text(ends.incoming()))
    await eventually("the read to wait", lambda: ends.port.waiting == 1)

    assert not reading.done()
    assert ends.port.take_outbound(10) == []
    assert ends.port.has_outbound() is False
    assert [record.getMessage() for record in caplog.records] == [
        "an item came for a call that has no channel up",
        "a half-close came for a call that has no channel up",
    ]
    reading.cancel()


@async_test
async def test_items_come_by_async_iteration_too() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    typed = Incoming(ends.incoming(), bytes.decode)
    ends.port.item(1, b"s")
    ends.port.item(2, b"t")
    ends.port.half_close(3)

    assert [read async for read in typed] == ["s", "t"]


@async_test
async def test_iteration_raises_the_error_that_ends_the_items() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    typed = Incoming(ends.incoming(), bytes.decode)
    ends.port.item(1, b"s")
    ends.port.item(3, b"gap")
    seen: list[str] = []

    async def read_all() -> None:
        async for read in typed:
            seen.append(read)  # noqa: PERF401

    with pytest.raises(IncomingError) as caught:
        await read_all()

    assert seen == ["s"]
    assert caught.value.fault is IncomingFault.OUT_OF_ORDER


# ---- the handler's items


@async_test
async def test_an_item_is_written_with_the_next_number_once_the_grant_covers_it() -> None:
    ends = opened(StreamKind.REQUEST_STREAM, None, 2, 10)
    sender = ends.sender()
    assert ends.wake.is_notified() is False

    await sender.send(b"ab")
    await sender.send(b"")

    assert ends.port.take_outbound(10) == [item(1, b"ab"), item(2, b"")]
    assert ends.wake.is_notified() is True


@async_test
async def test_a_send_without_credit_waits_and_completes_when_the_caller_grants_it() -> None:
    ends = opened(StreamKind.CHANNEL, None, 0, 0)
    sending = asyncio.ensure_future(ends.sender().send(b"held"))
    await eventually("the send to wait", lambda: ends.port.waiting == 1)
    assert not sending.done()
    assert ends.port.take_outbound(10) == []

    ends.port.credits(1, 4)
    await bounded("the send", sending)

    assert ends.port.take_outbound(10) == [item(1, b"held")]


@async_test
async def test_a_send_waits_for_bytes_when_the_items_are_there_and_for_items_when_bytes_are() -> (
    None
):
    ends = opened(StreamKind.CHANNEL, None, 3, 5)
    sender = ends.sender()
    await sender.send(b"123")

    sending = asyncio.ensure_future(sender.send(b"abc"))
    await eventually("the send to wait", lambda: ends.port.waiting == 1)
    ends.port.credits(0, 0)
    await eventually("the grant of nothing to be seen", lambda: ends.port.waiting == 1)
    assert not sending.done()
    ends.port.credits(0, 1)
    await bounded("the send", sending)

    await sender.send(b"")
    sending = asyncio.ensure_future(sender.send(b"x"))
    await eventually("the send to wait", lambda: ends.port.waiting == 1)
    ends.port.credits(1, 1)
    await bounded("the send", sending)

    assert ends.port.take_outbound(10) == [
        item(1, b"123"),
        item(2, b"abc"),
        item(3, b""),
        item(4, b"x"),
    ]


@async_test
async def test_the_credits_of_a_stream_request_are_ignored_as_it_has_no_down(
    caplog: pytest.LogCaptureFixture,
) -> None:
    ends = opened(StreamKind.STREAM_REQUEST, None, 0, 0)
    with caplog.at_level(logging.DEBUG, logger="ostrel.responder"):
        ends.port.credits(5, 50)

    sending = asyncio.ensure_future(ends.sender().send(b"x"))
    await eventually("the send to wait", lambda: ends.port.waiting == 1)

    assert not sending.done()
    assert [record.getMessage() for record in caplog.records] == [
        "credits came for a call that has no channel down"
    ]
    sending.cancel()


@async_test
async def test_two_senders_that_wait_are_each_numbered_once_in_the_order_they_began_to_wait() -> (
    None
):
    ends = opened(StreamKind.CHANNEL, None, 0, 0)
    first = asyncio.ensure_future(ends.sender().send(b"a"))
    await eventually("the first send to wait", lambda: ends.port.waiting == 1)
    second = asyncio.ensure_future(ends.sender().send(b"b"))
    await eventually("the second send to wait", lambda: ends.port.waiting == 2)

    ends.port.credits(2, 2)
    await bounded("both sends", asyncio.gather(first, second))

    assert ends.port.take_outbound(10) == [item(1, b"a"), item(2, b"b")]


@async_test
async def test_a_stopped_attempt_refuses_a_send_even_with_credit_and_writes_nothing() -> None:
    ends = opened(StreamKind.CHANNEL, None, 5, 50)
    why = StreamEnded(OutcomeCode.STREAM_INTERRUPTED, "SEQ_GAP")
    ends.stop_with(why)

    with pytest.raises(ItemSendError) as caught:
        await ends.sender().send(b"x")

    assert (caught.value.fault, caught.value.cancelled) == (SendFault.STOPPED, why)
    assert ends.port.take_outbound(10) == []


@async_test
async def test_a_send_that_waits_is_woken_by_the_stop_and_writes_nothing() -> None:
    ends = opened(StreamKind.CHANNEL, None, 0, 0)

    async def send() -> ItemSendError:
        with pytest.raises(ItemSendError) as caught:
            await ends.sender().send(b"x")
        return caught.value

    sending = asyncio.ensure_future(send())
    await eventually("the send to wait", lambda: ends.port.waiting == 1)

    ends.stop_with(SessionLost())
    ends.port.credits(1, 1)

    error = await bounded("the send", sending)
    assert (error.fault, error.cancelled) == (SendFault.STOPPED, SessionLost())
    assert ends.port.take_outbound(10) == []


@async_test
async def test_a_typed_sender_encodes_the_item_it_is_given() -> None:
    ends = opened(StreamKind.REQUEST_STREAM, None, 1, 100)
    sender: Sender[str] = Sender(ends.sender(), lambda text: text.upper().encode())

    await sender.send("shout")

    assert ends.port.take_outbound(10) == [item(1, b"SHOUT")]


def test_what_a_refused_send_says() -> None:
    assert str(ItemSendError(SendFault.ITEM_TOO_LARGE, size=11, limit=10)) == (
        "an item of 11 bytes is over the 10 the op allows"
    )
    assert str(ItemSendError(SendFault.TOO_MANY_ITEMS, limit=2)) == (
        "the op allows 2 items and all were sent"
    )
    assert str(ItemSendError(SendFault.STOPPED, cancelled=Gone())) == (
        "the attempt has ended on the node"
    )


# ---- what the session writes


@async_test
async def test_the_session_takes_no_more_frames_than_it_has_room_for_and_the_rest_wait() -> None:
    ends = opened(StreamKind.CHANNEL, b"carried", 4, 100)
    sender, incoming = ends.sender(), ends.incoming()
    for payload in (b"a", b"b", b"c"):
        await sender.send(payload)
    assert await text(incoming) == "carried"

    assert ends.port.take_outbound(0) == []
    assert ends.port.has_outbound() is True
    assert ends.port.take_outbound(2) == [item(1, b"a"), item(2, b"b")]
    assert ends.port.has_outbound() is True
    assert ends.port.take_outbound(2) == [item(3, b"c"), OutboundCredits(1, 7)]
    assert ends.port.has_outbound() is False


@async_test
async def test_a_grant_alone_is_outbound_and_is_taken_when_there_is_room() -> None:
    ends = opened(StreamKind.STREAM_REQUEST, b"abc")
    await text(ends.incoming())

    assert ends.port.has_outbound() is True
    assert ends.port.take_outbound(1) == [OutboundCredits(1, 3)]
    assert ends.port.has_outbound() is False


@async_test
async def test_an_item_over_the_largest_the_op_allows_is_refused_before_credit_is_waited_for() -> (
    None
):
    ends = opened(StreamKind.CHANNEL, None, 0, 0, max_item_bytes=10)

    with pytest.raises(ItemSendError) as caught:
        await bounded("the refusal", ends.sender().send(b"\0" * 11))

    assert (caught.value.fault, caught.value.size, caught.value.limit) == (
        SendFault.ITEM_TOO_LARGE,
        11,
        10,
    )
    assert ends.port.take_outbound(10) == []
    assert ends.port.has_outbound() is False


@async_test
async def test_an_item_of_exactly_the_largest_is_sent_and_a_refused_one_costs_no_credit() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 10, max_item_bytes=10)
    sender = ends.sender()

    with pytest.raises(ItemSendError) as caught:
        await sender.send(b"\0" * 11)
    await bounded("the send", sender.send(b"\1" * 10))

    assert caught.value.fault is SendFault.ITEM_TOO_LARGE
    assert ends.port.take_outbound(10) == [item(1, b"\1" * 10)]


@async_test
async def test_an_item_past_the_items_the_op_allows_is_refused_and_does_not_count() -> None:
    ends = opened(StreamKind.CHANNEL, None, 9, 900, max_item_bytes=100, max_items=2)
    sender = ends.sender()
    await sender.send(b"a")
    await sender.send(b"b")

    refusals = []
    for payload in (b"c", b"d"):
        with pytest.raises(ItemSendError) as caught:
            await sender.send(payload)
        refusals.append((caught.value.fault, caught.value.limit))

    assert refusals == [(SendFault.TOO_MANY_ITEMS, 2), (SendFault.TOO_MANY_ITEMS, 2)]


@async_test
async def test_what_comes_after_the_error_that_ends_the_items_is_ignored() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    incoming = ends.incoming()
    ends.port.item(2, b"gap")
    ends.port.item(1, b"in order, but too late")
    ends.port.half_close(1)

    error = await failure(incoming)

    assert (error.fault, error.expected, error.got) == (IncomingFault.OUT_OF_ORDER, 1, 2)
    assert await text(incoming) is None


@async_test
async def test_what_comes_after_the_end_of_the_items_is_ignored() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    incoming = ends.incoming()
    ends.port.half_close(1)
    assert await text(incoming) is None

    ends.port.item(1, b"late")
    ends.port.half_close(7)

    assert await text(incoming) is None
    assert ends.port.take_outbound(10) == []


@async_test
async def test_a_half_close_with_another_number_than_the_first_ends_the_items_with_an_error() -> (
    None
):
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    incoming = ends.incoming()
    ends.port.half_close(1)
    ends.port.half_close(2)

    error = await failure(incoming)

    assert error.fault is IncomingFault.ITEM_AFTER_HALF_CLOSE


@async_test
async def test_a_half_close_after_a_violation_does_not_replace_it() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    incoming = ends.incoming()
    ends.port.item(3, b"gap")
    ends.port.half_close(9)

    error = await failure(incoming)

    assert (error.fault, error.expected, error.got) == (IncomingFault.OUT_OF_ORDER, 1, 3)


@async_test
async def test_a_read_that_is_cancelled_while_it_waits_leaves_nothing_waiting() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    reading = asyncio.ensure_future(text(ends.incoming()))
    await eventually("the read to wait", lambda: ends.port.waiting == 1)

    reading.cancel()
    await asyncio.wait({reading})

    assert ends.port.waiting == 0


def waiting_for_a_stop() -> bool:
    return any(
        getattr(task.get_coro(), "__qualname__", "") == "Stop.wait" and not task.done()
        for task in asyncio.all_tasks()
    )


@async_test
async def test_a_read_that_was_woken_by_an_item_leaves_no_task_waiting_for_the_stop() -> None:
    ends = opened(StreamKind.CHANNEL, None, 1, 1)
    reading = asyncio.ensure_future(text(ends.incoming()))
    await eventually("the read to wait for the stop", waiting_for_a_stop)
    ends.port.item(1, b"x")
    await bounded("the item", reading)

    await eventually("the wait for the stop to end", lambda: not waiting_for_a_stop())


class Held(bytearray):
    """A payload a test can watch the release of."""


@async_test
async def test_a_stopped_attempt_lets_go_of_the_items_it_held() -> None:
    # CPython frees an object the moment its last reference goes, so nothing here waits for a
    # collector, and nothing asserts about reference cycles.
    ends = opened(StreamKind.STREAM_REQUEST, None, 0, 0)
    incoming = ends.incoming()
    held = Held(b"held")
    watch = weakref.ref(held)
    ends.port.item(1, cast("bytes", held))
    del held
    assert watch() is not None
    ends.stop_with(Gone())

    error = await failure(incoming)

    assert error.fault is IncomingFault.STOPPED
    assert watch() is None
