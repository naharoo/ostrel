from __future__ import annotations

import asyncio
import logging
from typing import TYPE_CHECKING

import pytest

from ostrel import waits
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import RpcCode
from ostrel.responder import frames
from ostrel.responder.handled import CancelReported, Handled
from ostrel.responder.handlers import Handler, Handlers
from ostrel.responder.ready import Ready
from ostrel.responder.reported import DRAIN_TIMEOUT, Failed
from ostrel.responder.serve_error import ServeError, ServeFault
from ostrel.responder.violation import SessionViolation, SessionViolationKind
from ostrel.token import TokenError
from support import session_frames as s
from support.aio import async_test, bounded, eventually
from support.attempt_kit import STREAM_OP
from support.handlers_kit import CREATE, DESCRIPTOR, OTHER_HASH, QUOTE
from support.peer import ScriptedPeer
from support.serving import (
    accepted,
    grant_of,
    next_session,
    registered,
    responder,
    run,
    serving,
)
from support.stream_kit import channel_of
from support.wired import Wired

if TYPE_CHECKING:
    from ostrel.responder.cancelled import Cancelled
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.serve import Serve
    from support.session_node import SessionNode

LOGGER = "ostrel.responder"
UNHELD_REG = "r_0192e0a0-7b3c-7000-8000-0000000000ff"


async def next_kind(node: SessionNode, kind: str) -> pb.SessionClientFrame:
    """The next frame of `kind`, skipping the others the responder wrote on the way."""
    frame = await node.next()
    while frame.WhichOneof("frame") != kind:
        frame = await node.next()
    return frame


def holding(
    op: str, started: asyncio.Event, seen: list[Cancelled], begun: list[str] | None = None
) -> Handler:
    async def run_until_stopped(ctx: Ctx, _payload: bytes) -> Handled:
        started.set()
        if begun is not None:
            begun.append(op)
        seen.append(await ctx.cancelled())
        return CancelReported()

    return Handler.unary(op, run_until_stopped)


def two_contracts(
    wired: Wired, started: asyncio.Event, seen: list[Cancelled], begun: list[str]
) -> Serve:
    quotes = Handlers(
        content_hash=OTHER_HASH,
        descriptor_set=DESCRIPTOR,
        entries=[holding(QUOTE, started, seen, begun)],
    )
    return (
        responder(wired, serving(holding(CREATE, started, seen, begun)))
        .drain_timeout(10.0)
        .and_serve(quotes)
        .group("quotes")
        .capacity(1)
        .drain_timeout(60.0)
    )


# ---- the ready signal and the registrations


@async_test
async def test_a_second_answer_to_the_ready_signal_changes_nothing() -> None:
    ready = Ready()
    sender = ready.sender()

    sender.send(None)
    sender.send(ServeError.stopped_before_ready())

    await bounded("the ready signal", ready.wait())


@async_test
async def test_run_serves_until_the_node_refuses_for_good() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        task = asyncio.ensure_future(responder(wired).run())
        node = await accepted(wired)

        node.end(RpcCode.PERMISSION_DENIED.value, "no")

        with pytest.raises(ServeError) as refused:
            await bounded("the end of the responder", task)
        assert refused.value.fault is ServeFault.REFUSED


@async_test
async def test_a_registration_refused_among_several_names_it_and_gives_up_the_others() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        seen: list[Cancelled] = []
        running = run(wired, two_contracts(wired, asyncio.Event(), seen, []))
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")
        await node.next_of("register")
        node.send(s.registered())

        node.send(s.register_failed(reg_ref="registration-1", violations=["no quotes"]))
        deregistered = await next_kind(node, "deregister")

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.ONE_REGISTRATION_REFUSED
        assert error.group == "quotes"
        assert error.violations == ("no quotes",)
        assert deregistered.deregister.reg_id == s.REG


@async_test
async def test_a_registered_for_a_registration_nobody_asked_for_is_ignored() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")

        node.send(s.registered(reg_ref="nobody"))
        node.send(s.registered())

        assert grant_of(await node.next_of("grant")) == (s.REG, 2)
        await running.abandon()


@async_test
async def test_a_registered_the_node_sends_again_grants_nothing_more() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.registered())
        node.send(s.invocation())
        result = await node.next_of("result")

        assert result.result.payload == b"request"
        await running.abandon()


# ---- what the node says about the session


@async_test
async def test_a_node_that_serves_this_release_only_as_deprecated_is_warned_of(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)
        with caplog.at_level(logging.WARNING, logger=LOGGER):
            node.send(s.welcome(deprecated=True))
            await node.next_of("register")

        assert "the node serves this sdk release only as deprecated" in caplog.messages
        await running.abandon()


@async_test
async def test_a_frame_without_a_kind_is_a_violation_of_the_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(pb.SessionServerFrame())

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.VIOLATED
        assert isinstance(error.cause, SessionViolation)
        assert error.cause.kind is SessionViolationKind.EMPTY_FRAME


@async_test
async def test_a_reauth_answer_changes_nothing_the_session_goes_on() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.reauth_ok())
        node.send(s.invocation())

        assert (await next_kind(node, "result")).result.payload == b"request"
        await running.abandon()


@async_test
async def test_a_heartbeat_answer_that_lists_a_running_attempt_changes_nothing() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        handlers = serving(holding(CREATE, started, seen))
        running, node = await registered(wired, responder(wired, handlers))
        node.send(s.invocation())
        await bounded("the handler", started.wait())

        node.send(s.heartbeat_ack(attempts=[(s.attempt(), pb.AttemptState.RUNNING, "")]))
        node.send(s.cancel(reason="now"))
        await next_kind(node, "result")

        assert [type(why).__name__ for why in seen] == ["Requested"]
        await running.abandon()


@async_test
async def test_a_registration_the_node_no_longer_holds_ends_the_session_and_is_resumed() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, first = await registered(wired)
        connection = first.stream._connection

        first.send(s.heartbeat_ack(registrations=[(s.REG, False)]))
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)

        assert second.hello.hello.resume.previous_session_id == s.SESSION
        await running.abandon()


# ---- invocations the responder cannot run


@async_test
async def test_an_invocation_naming_a_registration_the_responder_does_not_hold_fails(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        with caplog.at_level(logging.WARNING, logger=LOGGER):
            node.send(s.invocation(reg_id=UNHELD_REG))
            result = await next_kind(node, "result")

        assert result.result.failure.detail == Failed.UNKNOWN_REGISTRATION.detail
        assert "an invocation names a registration this responder does not hold" in caplog.messages
        await running.abandon()


@async_test
async def test_an_invocation_that_is_sent_twice_is_run_once_and_the_second_is_ignored(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        handlers = serving(holding(CREATE, started, seen))
        running, node = await registered(wired, responder(wired, handlers))
        node.send(s.invocation())
        await bounded("the handler", started.wait())

        with caplog.at_level(logging.WARNING, logger=LOGGER):
            node.send(s.invocation())
            node.send(s.cancel())
            await next_kind(node, "result")

        assert [message for message in caplog.messages if message.startswith("an invocation")] == [
            f"an invocation was ignored: {frames_attempt_text()}"
        ]
        await running.abandon()


def frames_attempt_text() -> str:
    from ostrel.responder.attempts import AttemptsError  # noqa: PLC0415
    from ostrel.responder.ids import AttemptRef  # noqa: PLC0415

    return str(AttemptsError(AttemptRef(s.CALL, "", 1)))


@async_test
async def test_an_invocation_without_an_attempt_is_dropped(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        with caplog.at_level(logging.WARNING, logger=LOGGER):
            node.send(pb.SessionServerFrame(invocation=pb.Invocation(op=CREATE, reg_id=s.REG)))
            node.send(s.invocation())
            await next_kind(node, "result")

        assert [message for message in caplog.messages if "dropped" in message] == [
            f"an invocation was dropped: {frames.InvocationFault.NO_ATTEMPT}"
        ]
        await running.abandon()


@async_test
async def test_an_invocation_the_responder_cannot_read_is_reported_failed_as_unreadable() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.invocation(time_left=-1.0))
        result = await next_kind(node, "result")

        assert result.result.failure.detail == Failed.UNREADABLE_INVOCATION.detail
        await running.abandon()


@async_test
async def test_an_unreadable_invocation_of_an_unheld_registration_is_an_unknown_one() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.invocation(time_left=-1.0, reg_id=UNHELD_REG))
        result = await next_kind(node, "result")

        assert result.result.failure.detail == Failed.UNKNOWN_REGISTRATION.detail
        await running.abandon()


@async_test
async def test_an_unreadable_invocation_sent_twice_is_reported_once(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        with caplog.at_level(logging.WARNING, logger=LOGGER):
            node.send(s.invocation(time_left=-1.0))
            await next_kind(node, "result")
            node.send(s.invocation(time_left=-1.0))
            node.send(s.invocation(call=s.OTHER_CALL))
            await next_kind(node, "result")

        assert [message for message in caplog.messages if "ignored" in message] == [
            f"an invocation was ignored: {frames_attempt_text()}"
        ]
        await running.abandon()


@async_test
async def test_an_acknowledgement_of_a_result_the_responder_holds_none_of_is_ignored(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        with caplog.at_level(logging.DEBUG, logger=LOGGER):
            node.send(s.result_ack(s.attempt(s.OTHER_CALL)))
            node.send(s.invocation())
            await next_kind(node, "result")

        assert any(
            message.startswith("the node answered a result this responder holds none of")
            for message in caplog.messages
        )
        await running.abandon()


@async_test
async def test_a_result_the_node_asks_for_again_is_sent_again_after_the_backoff() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)
        node.send(s.invocation(payload=b"kept"))
        first = await next_kind(node, "result")

        node.send(s.result_ack(accepted=False, retry=True))
        await wired.clock.until_asleep(waits.SESSION_RESULT_RETRY)
        wired.clock.advance(0.1)
        second = await next_kind(node, "result")

        assert second.result == first.result
        await running.abandon()


# ---- tokens


@async_test
async def test_a_session_whose_token_cannot_be_had_when_welcomed_is_served_and_not_reauthenticated(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        wired.issued.lifetime = 1
        running = run(wired, responder(wired))
        node = await accepted(wired)
        wired.issued.failure = TokenError("refused")
        wired.clock.advance(1.0)
        node.send(s.welcome())
        await node.next_of("register")
        node.send(s.registered())
        await node.next_of("grant")
        await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)

        with caplog.at_level(logging.WARNING, logger=LOGGER):
            wired.clock.advance(10.0)
            await node.next_of("heartbeat")
            await eventually(
                "the warning",
                lambda: any("could not be re-authenticated" in m for m in caplog.messages),
            )

        await running.abandon()


# ---- progress and streams


@async_test
async def test_progress_is_not_sent_to_a_node_that_does_not_take_it() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        reported = asyncio.Event()

        async def reporting(ctx: Ctx, _payload: bytes) -> Handled:
            ctx.progress(10, "one")
            reported.set()
            await ctx.cancelled()
            return CancelReported()

        handlers = serving(Handler.unary(CREATE, reporting))
        running, node = await registered(
            wired, responder(wired, handlers), capabilities=("resume", "drain_ack")
        )
        node.send(s.invocation())
        await bounded("the progress", reported.wait())

        beats = []
        for _ in range(2):
            await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)
            wired.clock.advance(10.0)
            beats.append(await node.next_of("heartbeat"))
            node.send(s.heartbeat_ack())

        assert [
            [entry.HasField("progress") for entry in beat.heartbeat.in_flight] for beat in beats
        ] == [[False], [False]]
        await running.abandon()


@async_test
async def test_the_credits_the_caller_grants_let_a_stream_handler_send_more_items() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)

        async def three(_ctx: Ctx, _items: object, out: object) -> Handled:
            from ostrel.responder.handled import Response  # noqa: PLC0415

            for payload in (b"a", b"b", b"c"):
                await out.send(payload)  # type: ignore[attr-defined]
            return Response(b"")

        running, node = await registered(
            wired, responder(wired, serving(channel_of(three, STREAM_OP)))
        )
        invocation = s.invocation(op=STREAM_OP, pattern=pb.CHANNEL, payload=b"first")
        invocation.invocation.initial_credits = 1
        invocation.invocation.initial_credit_bytes = 100
        node.send(invocation)
        first = await next_kind(node, "item")

        node.send(s.stream_credits(items=2, size=100))
        second = await next_kind(node, "item")
        third = await next_kind(node, "item")

        assert [first.item.payload, second.item.payload, third.item.payload] == [b"a", b"b", b"c"]
        await running.abandon()


# ---- the drain of several registrations


@async_test
async def test_each_registration_drains_for_as_long_as_its_own_drain_timeout() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        begun: list[str] = []
        running = run(wired, two_contracts(wired, started, seen, begun))
        node = await accepted(wired)
        node.send(s.welcome(heartbeat=300.0, lease=600.0))
        await node.next_of("register")
        await node.next_of("register")
        node.send(s.registered())
        node.send(s.registered(reg_ref="registration-1", reg_id=s.OTHER_REG))
        node.send(s.invocation())
        node.send(s.invocation(op=QUOTE, reg_id=s.OTHER_REG, call=s.OTHER_CALL))
        await eventually("both handlers", lambda: sorted(begun) == sorted([CREATE, QUOTE]))
        running.shut_down()
        await next_kind(node, "drain")
        await wired.clock.until_asleep(waits.SESSION_DRAIN)

        wired.clock.advance(10.0)
        first = await next_kind(node, "result")
        await wired.clock.until_asleep(waits.SESSION_DRAIN)
        wired.clock.advance(50.0)
        second = await next_kind(node, "result")
        deregistered = [(await next_kind(node, "deregister")).deregister.reg_id for _ in range(2)]
        node.end()

        assert first.result.ref.call_id == s.CALL
        assert first.result.failure.detail_code == DRAIN_TIMEOUT
        assert second.result.ref.call_id == s.OTHER_CALL
        assert deregistered == [s.REG, s.OTHER_REG]
        assert await running.outcome() is None


# ---- opening the session


@async_test
async def test_a_node_that_does_not_answer_the_opening_is_tried_again_on_a_new_connection() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        first = await accepted(wired)
        await wired.clock.until_asleep(waits.SESSION_OPEN)

        wired.clock.advance(2.0)
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await accepted(wired)

        assert second.hello == frames.hello(None)
        assert second.stream._connection is not first.stream._connection
        await running.abandon()


@async_test
async def test_a_node_that_refuses_the_opening_for_now_is_tried_again_after_the_backoff() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        first = await accepted(wired)
        connection = first.stream._connection

        first.end(RpcCode.UNAVAILABLE.value, "busy")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)

        assert second.hello == frames.hello(None)
        await running.abandon()


@async_test
async def test_a_shutdown_while_the_session_is_being_opened_ends_the_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        await accepted(wired)
        await wired.clock.until_asleep(waits.SESSION_OPEN)

        running.shut_down()

        assert await running.outcome() is None


@async_test
async def test_a_responder_that_shut_down_stops_waiting_for_its_handlers_when_its_time_is_up() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        handlers = serving(holding(CREATE, started, seen))
        running, first = await registered(wired, responder(wired, handlers).drain_timeout(30.0))
        connection = first.stream._connection
        first.send(s.invocation())
        await bounded("the handler", started.wait())
        running.shut_down()
        await next_kind(first, "drain")

        first.end(RpcCode.UNAVAILABLE.value, "going away")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        await next_session(connection)
        await wired.clock.until_asleep(waits.RECONNECT_DEADLINE)
        wired.clock.advance(30.0)

        assert await running.outcome() is None


@async_test
async def test_a_resumed_session_of_a_responder_that_shut_down_drains_at_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        handlers = serving(holding(CREATE, started, seen))
        running, first = await registered(wired, responder(wired, handlers).drain_timeout(30.0))
        connection = first.stream._connection
        first.send(s.invocation())
        await bounded("the handler", started.wait())
        running.shut_down()
        await next_kind(first, "drain")

        first.end(RpcCode.UNAVAILABLE.value, "going away")
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        second = await next_session(connection)
        second.send(s.welcome())
        second.send(s.registered())

        assert (await next_kind(second, "drain")).WhichOneof("frame") == "drain"
        await running.abandon()


@async_test
async def test_a_node_that_goes_away_from_a_responder_that_shut_down_is_not_waited_for() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)
        running.shut_down()
        await next_kind(node, "drain")

        node.send(s.go_away(5.0))
        node.end(RpcCode.UNAVAILABLE.value, "gone")

        assert await running.outcome() is None


@async_test
async def test_a_session_that_broke_under_a_responder_that_shut_down_is_not_reconnected() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)
        running.shut_down()
        await next_kind(node, "drain")

        node.end(RpcCode.UNAVAILABLE.value, "gone")

        assert await running.outcome() is None


@async_test
async def test_an_invocation_naming_no_registration_is_unreadable_to_a_responder_holding_several(
    caplog: pytest.LogCaptureFixture,
) -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, two_contracts(wired, asyncio.Event(), [], []))
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")
        await node.next_of("register")
        node.send(s.registered())
        node.send(s.registered(reg_ref="registration-1", reg_id=s.OTHER_REG))

        with caplog.at_level(logging.WARNING, logger=LOGGER):
            node.send(s.invocation(reg_id=None))
            result = await next_kind(node, "result")

        assert result.result.failure.detail == Failed.UNREADABLE_INVOCATION.detail
        assert caplog.messages == []
        await running.abandon()


@async_test
async def test_an_opening_the_node_does_not_answer_is_one_wait_of_the_opening_bound() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        await accepted(wired)
        await wired.clock.until_asleep(waits.SESSION_OPEN)

        wired.clock.advance(wired.gateway.bounds.session_open_start)
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)

        assert wired.clock.ended(waits.SESSION_OPEN) == 1
        await running.abandon()


@async_test
async def test_an_opening_nobody_answers_doubles_the_bound_of_the_next() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        await accepted(wired)
        await wired.clock.until_asleep(waits.SESSION_OPEN)
        start = wired.gateway.bounds.session_open_start
        wired.clock.advance(start)
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        wired.clock.advance(0.1)
        await accepted(wired)
        await wired.clock.until_asleep(waits.SESSION_OPEN)

        wired.clock.advance(start)

        assert wired.clock.asleep(waits.SESSION_OPEN) == 1
        wired.clock.advance(start)
        await wired.clock.until_asleep(waits.RECONNECT_BACKOFF)
        assert wired.clock.ended(waits.SESSION_OPEN) == 2
        await running.abandon()
