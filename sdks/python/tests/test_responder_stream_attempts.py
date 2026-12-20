from __future__ import annotations

import asyncio
import logging
from dataclasses import replace
from typing import TYPE_CHECKING

from opentelemetry import trace

from ostrel.outcome import OutcomeCode
from ostrel.responder.attempts import Attempts
from ostrel.responder.cancelled import SessionLost, StreamEnded
from ostrel.responder.handled import CancelReported, Response
from ostrel.responder.handlers import Handler
from ostrel.responder.pattern import StreamKind
from ostrel.responder.reported import Failed
from ostrel.responder.stream import (
    IncomingError,
    IncomingFault,
    ItemSendError,
    OutboundCredits,
    OutboundItem,
    SendFault,
)
from ostrel.timing import Time
from ostrel.waits import HANDLER_DEADLINE
from support import session_frames as s
from support.aio import async_test, bounded, eventually
from support.attempt_kit import FIRST, OP, SECOND, STREAM_OP, THIRD, Gate, handler_of, invoked
from support.manual_time import ManualTime
from support.stream_kit import (
    channel_of,
    request_streaming,
    shouting,
    stream_invoked,
    stream_requesting,
)

if TYPE_CHECKING:
    import pytest

    from ostrel.responder.ctx import Ctx
    from ostrel.responder.handled import Handled
    from ostrel.responder.ids import AttemptRef
    from ostrel.responder.reported import Reported
    from ostrel.responder.stream import RawIncoming, RawSender


def made() -> tuple[Attempts, ManualTime]:
    source = ManualTime()
    return Attempts(Time(source), trace.NoOpTracer()), source


async def finished(attempts: Attempts) -> AttemptRef:
    return await bounded("a handler to finish", attempts.finish_next())


def sent(seq: int, payload: bytes) -> OutboundItem:
    return OutboundItem(seq, payload)


def due(attempts: Attempts) -> list[tuple[AttemptRef, Reported]]:
    return attempts.due_results()


@async_test
async def test_a_channel_handler_is_started_with_the_ends_of_its_stream() -> None:
    attempts, _source = made()
    attempts.start(stream_invoked(s.CALL, StreamKind.CHANNEL, b"first", 4, 100), shouting())

    attempts.stream_item(FIRST, 2, b"second")
    attempts.stream_half_close(FIRST, 3)
    await finished(attempts)

    assert attempts.take_stream_frames(10) == [
        (FIRST, sent(1, b"FIRST")),
        (FIRST, sent(2, b"SECOND")),
        (FIRST, OutboundCredits(2, 11)),
    ]
    assert attempts.has_stream_backlog() is False


@async_test
async def test_a_request_stream_handler_is_given_the_request_and_a_stream_request_its_items() -> (
    None
):
    attempts, _source = made()

    async def watch(_ctx: Ctx, request: bytes, out: RawSender) -> Handled:
        await out.send(request)
        return Response(b"")

    async def total(_ctx: Ctx, items: RawIncoming) -> Handled:
        count = 0
        while (read := await items.next()) is not None:
            count += len(read)
        return Response(str(count).encode())

    attempts.start(
        stream_invoked(s.CALL, StreamKind.REQUEST_STREAM, b"the request", 1, 100),
        request_streaming(watch),
    )
    attempts.start(
        stream_invoked(s.OTHER_CALL, StreamKind.STREAM_REQUEST, None, 0, 0),
        stream_requesting(total),
    )
    attempts.stream_item(SECOND, 1, b"abc")
    attempts.stream_item(SECOND, 2, b"de")
    attempts.stream_half_close(SECOND, 3)
    await finished(attempts)
    await finished(attempts)

    assert attempts.take_stream_frames(10) == [
        (FIRST, sent(1, b"the request")),
        (SECOND, OutboundCredits(2, 5)),
    ]
    assert due(attempts) == [(FIRST, Response(b"")), (SECOND, Response(b"5"))]


@async_test
async def test_an_invocation_of_another_pattern_than_its_handler_serves_runs_nothing() -> None:
    ran: list[str] = []

    async def marking(_ctx: Ctx, _items: RawIncoming, _out: RawSender) -> Handled:
        ran.append("ran")
        return Response(b"")

    async def plain(_ctx: Ctx, _payload: bytes) -> Handled:
        ran.append("ran")
        return Response(b"")

    attempts, _source = made()
    attempts.start(
        stream_invoked(s.CALL, StreamKind.REQUEST_STREAM, b"r", 1, 1), channel_of(marking)
    )
    attempts.start(
        stream_invoked(s.OTHER_CALL, StreamKind.CHANNEL, None, 1, 1, op=OP),
        handler_of(plain),
    )
    attempts.start(invoked(call=s.THIRD_CALL), channel_of(marking))

    assert ran == []
    assert due(attempts) == [
        (FIRST, Failed.WRONG_PATTERN),
        (SECOND, Failed.WRONG_PATTERN),
        (THIRD, Failed.WRONG_PATTERN),
    ]


@async_test
async def test_the_result_of_a_streaming_attempt_waits_until_every_item_before_it_was_taken() -> (
    None
):
    attempts, _source = made()

    async def two(_ctx: Ctx, _request: bytes, out: RawSender) -> Handled:
        await out.send(b"a")
        await out.send(b"b")
        return Response(b"")

    async def none(_ctx: Ctx, _request: bytes, _out: RawSender) -> Handled:
        return Response(b"no items")

    attempts.start(
        stream_invoked(s.CALL, StreamKind.REQUEST_STREAM, b"r", 2, 10),
        request_streaming(two),
    )
    attempts.start(
        stream_invoked(s.OTHER_CALL, StreamKind.REQUEST_STREAM, b"r", 0, 0),
        request_streaming(none),
    )
    await finished(attempts)
    await finished(attempts)

    assert due(attempts) == [(SECOND, Response(b"no items"))]
    assert attempts.take_stream_frames(1) == [(FIRST, sent(1, b"a"))]
    assert due(attempts) == []
    assert attempts.take_stream_frames(1) == [(FIRST, sent(2, b"b"))]
    assert due(attempts) == [(FIRST, Response(b""))]


@async_test
async def test_stream_frames_come_one_attempt_at_a_time_in_attempt_order_within_the_room() -> None:
    attempts, _source = made()

    async def two(_ctx: Ctx, _request: bytes, out: RawSender) -> Handled:
        await out.send(b"x")
        await out.send(b"y")
        return Response(b"")

    for call in (s.OTHER_CALL, s.CALL):
        attempts.start(
            stream_invoked(call, StreamKind.REQUEST_STREAM, b"r", 3, 10), request_streaming(two)
        )
    await finished(attempts)
    await finished(attempts)

    assert attempts.has_stream_backlog() is True
    assert attempts.take_stream_frames(3) == [
        (FIRST, sent(1, b"x")),
        (FIRST, sent(2, b"y")),
        (SECOND, sent(1, b"x")),
    ]
    assert attempts.take_stream_frames(3) == [(SECOND, sent(2, b"y"))]
    assert attempts.has_stream_backlog() is False


@async_test
async def test_frames_of_a_stream_for_an_attempt_nobody_runs_or_a_unary_one_change_nothing(
    caplog: pytest.LogCaptureFixture,
) -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(invoked(), gate.handler())

    with caplog.at_level(logging.DEBUG, logger="ostrel.responder"):
        attempts.stream_item(SECOND, 1, b"x")
        attempts.stream_credits(FIRST, 1, 1)
        attempts.stream_item(FIRST, 1, b"x")
        attempts.stream_half_close(FIRST, 1)

    assert attempts.take_stream_frames(10) == []
    assert attempts.has_stream_backlog() is False
    assert attempts.in_flight() == [FIRST]
    assert [record.getMessage() for record in caplog.records] == [
        "a frame of a stream came for an attempt that has no stream"
    ] * 4


@async_test
async def test_the_grant_of_the_caller_lets_a_waiting_handler_send() -> None:
    attempts, _source = made()
    waiting = asyncio.Event()

    async def watch(_ctx: Ctx, _request: bytes, out: RawSender) -> Handled:
        waiting.set()
        await out.send(b"granted")
        return Response(b"")

    attempts.start(
        stream_invoked(s.CALL, StreamKind.REQUEST_STREAM, b"r", 0, 0), request_streaming(watch)
    )
    await bounded("the handler to start", waiting.wait())
    assert attempts.take_stream_frames(10) == []

    attempts.stream_credits(FIRST, 1, 7)
    await finished(attempts)

    assert attempts.take_stream_frames(10) == [(FIRST, sent(1, b"granted"))]


@async_test
async def test_aborting_the_streams_stops_their_handlers_and_forgets_their_attempts_not_unary() -> (
    None
):
    attempts, _source = made()
    waiting = asyncio.Event()
    told: list[object] = []

    async def late(ctx: Ctx, _items: RawIncoming, out: RawSender) -> Handled:
        waiting.set()
        why = await ctx.cancelled()
        try:
            await out.send(b"too late")
        except ItemSendError as error:
            told.append((why, error.fault, error.cancelled))
        return Response(b"")

    gate = Gate()
    attempts.start(stream_invoked(s.CALL, StreamKind.CHANNEL, None, 4, 100), channel_of(late))
    attempts.start(stream_invoked(s.OTHER_CALL, StreamKind.CHANNEL, b"queued", 4, 100), shouting())
    attempts.start(invoked(call=s.THIRD_CALL), gate.handler())
    await bounded("the handler to start", waiting.wait())
    await bounded("the unary handler to start", gate.started.wait())

    attempts.abort_streams()

    assert attempts.in_flight() == [THIRD]
    assert attempts.take_stream_frames(10) == []
    assert attempts.has_stream_backlog() is False
    gate.open.set()
    assert await finished(attempts) == THIRD
    assert due(attempts) == [(THIRD, Response(b"answer"))]
    await eventually("the aborted handler to write", lambda: told != [])
    assert told == [(SessionLost(), SendFault.STOPPED, SessionLost())]
    assert attempts.take_stream_frames(10) == []


@async_test
async def test_the_handler_of_an_aborted_stream_is_told_the_session_was_lost_and_cannot_read() -> (
    None
):
    attempts, _source = made()
    waiting, done = asyncio.Event(), asyncio.Event()
    told: list[object] = []

    async def reading(ctx: Ctx, items: RawIncoming, _out: RawSender) -> Handled:
        waiting.set()
        await ctx.cancelled()
        try:
            await items.next()
        except IncomingError as error:
            told.append((error.fault, error.cancelled))
        done.set()
        return Response(b"")

    attempts.start(stream_invoked(s.CALL, StreamKind.CHANNEL, None, 4, 100), channel_of(reading))
    await bounded("the handler to start", waiting.wait())

    attempts.abort_streams()
    await bounded("the handler to finish", done.wait())

    assert told == [(IncomingFault.STOPPED, SessionLost())]
    assert attempts.take_stream_frames(10) == []


@async_test
async def test_the_end_of_a_stream_counts_as_the_node_asking_for_the_stop_so_a_hold_ends() -> None:
    attempts, source = made()

    async def cancelling(ctx: Ctx, _items: RawIncoming, _out: RawSender) -> Handled:
        await ctx.cancelled()
        return CancelReported()

    late = replace(stream_invoked(s.CALL, StreamKind.CHANNEL, None, 1, 1), time_left=1.0)
    attempts.start(late, channel_of(cancelling))
    await source.until_asleep(HANDLER_DEADLINE)
    source.advance(1.0)
    await bounded("the handler to end", asyncio.wait(set(attempts._tasks)))
    assert attempts.collect() == []
    assert due(attempts) == []

    attempts.stop(FIRST, StreamEnded(OutcomeCode.STREAM_INTERRUPTED, ""))

    assert due(attempts) == [(FIRST, CancelReported())]


@async_test
async def test_what_a_stream_handler_sends_wakes_the_session_through_the_attempts_signal() -> None:
    attempts, _source = made()

    async def watch(_ctx: Ctx, request: bytes, out: RawSender) -> Handled:
        await out.send(request)
        return Response(b"")

    assert attempts.progress_wake().is_notified() is False
    attempts.start(
        stream_invoked(s.CALL, StreamKind.REQUEST_STREAM, b"r", 1, 10), request_streaming(watch)
    )
    await finished(attempts)

    assert attempts.progress_wake().is_notified() is True


@async_test
async def test_a_stream_of_items_is_given_no_request_and_a_request_stream_its_request() -> None:
    attempts, _source = made()
    seen: list[tuple[str, bytes]] = []

    async def channel(_ctx: Ctx, request: bytes, _items: RawIncoming, _out: RawSender) -> Handled:
        seen.append(("channel", request))
        return Response(b"")

    async def watch(_ctx: Ctx, request: bytes, _items: RawIncoming, _out: RawSender) -> Handled:
        seen.append(("watch", request))
        return Response(b"")

    attempts.start(
        stream_invoked(s.CALL, StreamKind.CHANNEL, b"first item", 1, 1),
        Handler.channel(STREAM_OP, channel),
    )
    attempts.start(
        stream_invoked(s.OTHER_CALL, StreamKind.REQUEST_STREAM, b"the request", 1, 1),
        Handler.request_stream(STREAM_OP, watch),
    )
    await finished(attempts)
    await finished(attempts)

    assert sorted(seen) == [("channel", b""), ("watch", b"the request")]


@async_test
async def test_the_handlers_of_aborted_streams_are_kept_until_they_finish() -> None:
    attempts, _source = made()
    gate = Gate()
    attempts.start(stream_invoked(s.CALL, StreamKind.CHANNEL, None, 1, 1), shouting())
    attempts.start(invoked(call=s.OTHER_CALL), gate.handler())

    attempts.abort_streams()

    assert len(attempts._orphans) == 1
    await eventually("the aborted handler to end", lambda: attempts._orphans == set())


@async_test
async def test_the_room_given_is_shared_by_the_attempts_not_given_to_each() -> None:
    attempts, _source = made()

    async def three(_ctx: Ctx, _request: bytes, out: RawSender) -> Handled:
        for payload in (b"x", b"y", b"z"):
            await out.send(payload)
        return Response(b"")

    for call in (s.CALL, s.OTHER_CALL):
        attempts.start(
            stream_invoked(call, StreamKind.REQUEST_STREAM, b"r", 3, 10), request_streaming(three)
        )
    await finished(attempts)
    await finished(attempts)

    assert len(attempts.take_stream_frames(4)) == 4
    assert len(attempts.take_stream_frames(4)) == 2
    assert attempts.take_stream_frames(0) == []
