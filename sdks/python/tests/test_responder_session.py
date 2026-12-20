from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

from ostrel import waits
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import OutcomeCode
from ostrel.responder import frames
from ostrel.responder.cancelled import DeadlinePassed, Gone, Requested, SessionLost, StreamEnded
from ostrel.responder.handled import CancelReported, Response
from ostrel.responder.handlers import Handler
from ostrel.responder.reported import DRAIN_TIMEOUT, Failed
from ostrel.responder.serve_error import ServeError, ServeFault
from ostrel.responder.violation import SessionViolation, SessionViolationKind
from support import session_frames as s
from support.aio import async_test, bounded, eventually
from support.attempt_kit import STREAM_OP
from support.handlers_kit import CREATE
from support.peer import ScriptedPeer
from support.serving import accepted, grant_of, registered, responder, run, serving
from support.stream_kit import shouting
from support.wired import Wired

if TYPE_CHECKING:
    from ostrel.responder.cancelled import Cancelled
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.handled import Handled

OTHER_OP = "acme.orders.v1.Orders/Other"


def attempt_of(frame: pb.SessionClientFrame) -> tuple[str, int]:
    return frame.result.ref.call_id, frame.result.ref.attempt


async def holding(started: asyncio.Event, seen: list[Cancelled]) -> Handler:
    async def run_until_stopped(ctx: Ctx, _payload: bytes) -> Handled:
        started.set()
        seen.append(await ctx.cancelled())
        return CancelReported()

    return Handler.unary(CREATE, run_until_stopped)


# ---- opening, registering and granting


@async_test
async def test_a_responder_opens_its_session_with_a_hello_and_registers_once_welcomed() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)
        assert node.hello == frames.hello(None)

        node.send(s.welcome())
        register = (await node.next_of("register")).register

        assert (register.reg_ref, register.group, register.capacity) == (
            "registration",
            "orders",
            2,
        )
        await running.abandon()


@async_test
async def test_a_registered_session_grants_credits_up_to_its_capacity() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")
        node.send(s.registered())

        assert grant_of(await node.next_of("grant")) == (s.REG, 2)
        await running.abandon()


@async_test
async def test_the_responder_heartbeats_every_interval_and_lists_the_attempts_in_flight() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        running, node = await registered(
            wired, responder(wired, serving(await holding(started, seen)))
        )
        await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)

        wired.clock.advance(10.0)
        idle = await node.next_of("heartbeat")
        node.send(s.invocation())
        await bounded("the handler", started.wait())
        await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)
        wired.clock.advance(10.0)
        busy = await node.next_of("heartbeat")

        assert list(idle.heartbeat.in_flight) == []
        assert [entry.ref for entry in busy.heartbeat.in_flight] == [s.attempt()]
        await running.abandon()


# ---- invocations


@async_test
async def test_a_response_is_sent_as_the_result_and_the_credit_is_granted_again_once_acked() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.invocation(payload=b"hello"))
        result = await node.next_of("result")
        node.send(s.result_ack())
        granted = await node.next_of("grant")

        assert (result.result.ref, result.result.payload) == (s.attempt(), b"hello")
        assert grant_of(granted) == (s.REG, 1)
        await running.abandon()


@async_test
async def test_an_invocation_the_responder_granted_no_credit_for_ends_the_responder() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.invocation(call=s.CALL))
        node.send(s.invocation(call=s.OTHER_CALL))
        node.send(s.invocation(call=s.THIRD_CALL))

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.VIOLATED
        assert isinstance(error.cause, SessionViolation)
        assert error.cause.kind is SessionViolationKind.CREDITS_UNREQUESTED


@async_test
async def test_an_invocation_of_an_op_the_responder_serves_no_handler_for_is_failed() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.invocation(op=OTHER_OP))
        result = await node.next_of("result")

        assert result.result.failure.detail == Failed.NO_HANDLER.detail
        await running.abandon()


@async_test
async def test_a_cancel_the_node_asks_for_reaches_the_handler_with_its_reason() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        running, node = await registered(
            wired, responder(wired, serving(await holding(started, seen)))
        )
        node.send(s.invocation())
        await bounded("the handler", started.wait())

        node.send(s.cancel(reason="the customer gave up"))
        result = await node.next_of("result")

        assert seen == [Requested("the customer gave up")]
        assert result.result.WhichOneof("result") == "cancelled"
        await running.abandon()


@async_test
async def test_a_cancel_the_heartbeat_answer_asks_for_reaches_the_handler_with_its_reason() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        running, node = await registered(
            wired, responder(wired, serving(await holding(started, seen)))
        )
        node.send(s.invocation())
        await bounded("the handler", started.wait())

        node.send(
            s.heartbeat_ack(attempts=[(s.attempt(), pb.AttemptState.CANCEL_REQUESTED, "too late")])
        )
        await node.next_of("result")

        assert seen == [Requested("too late")]
        await running.abandon()


@async_test
async def test_an_attempt_the_node_says_is_gone_reaches_the_handler_and_is_not_answered() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        running, node = await registered(
            wired, responder(wired, serving(await holding(started, seen)))
        )
        node.send(s.invocation())
        await bounded("the handler", started.wait())

        node.send(s.heartbeat_ack(attempts=[(s.attempt(), pb.AttemptState.GONE, "")]))
        await eventually("the handler to be told", lambda: seen == [Gone()])
        freed = await node.next_of("grant")
        await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)
        wired.clock.advance(10.0)
        beat = await node.next_of("heartbeat")

        assert grant_of(freed) == (s.REG, 1)
        assert list(beat.heartbeat.in_flight) == []
        await running.abandon()


@async_test
async def test_the_deadline_of_the_attempt_reaches_the_handler_when_it_passes() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        seen: list[Cancelled] = []
        started = asyncio.Event()

        async def run_to_the_deadline(ctx: Ctx, _payload: bytes) -> Handled:
            started.set()
            seen.append(await ctx.cancelled())
            return Response(b"late")

        handlers = serving(Handler.unary(CREATE, run_to_the_deadline))
        running, node = await registered(wired, responder(wired, handlers))
        node.send(s.invocation(time_left=20.0))
        await bounded("the handler", started.wait())
        await wired.clock.until_asleep(waits.HANDLER_DEADLINE)

        wired.clock.advance(20.0)
        result = await node.next()
        while result.WhichOneof("frame") != "result":
            result = await node.next()

        assert seen == [DeadlinePassed()]
        assert result.result.payload == b"late"
        await running.abandon()


@async_test
async def test_a_result_the_node_refuses_for_good_ends_the_attempt_and_frees_its_credit() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)
        node.send(s.invocation())
        await node.next_of("result")

        node.send(s.result_ack(accepted=False, retry=False))

        assert grant_of(await node.next_of("grant")) == (s.REG, 1)
        await running.abandon()


@async_test
async def test_progress_is_sent_at_once_and_after_that_once_a_second() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        reported = asyncio.Event()
        held: list[Ctx] = []

        async def reporting(ctx: Ctx, _payload: bytes) -> Handled:
            held.append(ctx)
            ctx.progress(10, "one")
            reported.set()
            await ctx.cancelled()
            return CancelReported()

        running, node = await registered(
            wired, responder(wired, serving(Handler.unary(CREATE, reporting)))
        )
        node.send(s.invocation())
        await bounded("the first progress", reported.wait())
        first = await node.next_of("heartbeat")

        held[0].progress(20, "two")
        held[0].progress(30, "three")
        await wired.clock.until_asleep(waits.SESSION_PROGRESS)
        wired.clock.advance(1.0)
        second = await node.next_of("heartbeat")

        progress = [first, second]
        assert [
            (
                entry.heartbeat.in_flight[0].progress.percent,
                entry.heartbeat.in_flight[0].progress.message,
            )
            for entry in progress
        ] == [(10, "one"), (30, "three")]
        await running.abandon()


# ---- shutting down


@async_test
async def test_a_responder_that_shuts_down_with_nothing_in_flight_drains_and_gives_up() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        running.shut_down()
        await node.next_of("drain")
        node.send(s.drained())
        deregistered = await node.next_of("deregister")
        node.end()

        assert deregistered.deregister.reg_id == s.REG
        assert await running.outcome() is None


@async_test
async def test_a_responder_that_shuts_down_waits_for_the_handlers_and_their_acknowledgements() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)
        node.send(s.invocation())
        await node.next_of("result")

        running.shut_down()
        await node.next_of("drain")
        node.send(s.drained())
        node.send(s.result_ack())
        deregistered = await node.next_of("deregister")
        node.end()

        assert deregistered.deregister.reg_id == s.REG
        assert await running.outcome() is None


@async_test
async def test_a_responder_that_is_draining_grants_no_credit_for_the_attempts_it_finishes() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        running, node = await registered(
            wired, responder(wired, serving(await holding(started, seen)))
        )
        node.send(s.invocation())
        await bounded("the handler", started.wait())
        running.shut_down()
        await node.next_of("drain")

        node.send(s.cancel())
        await node.next_of("result")
        node.send(s.result_ack())
        node.send(s.drained())

        assert (await node.next_of("deregister")).deregister.reg_id == s.REG
        node.end()
        assert await running.outcome() is None


@async_test
async def test_the_handlers_still_running_when_the_drain_timeout_passes_are_reported_failed() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        started = asyncio.Event()
        seen: list[Cancelled] = []
        handlers = serving(await holding(started, seen))
        running, node = await registered(wired, responder(wired, handlers).drain_timeout(5.0))
        node.send(s.invocation())
        await bounded("the handler", started.wait())
        running.shut_down()
        await node.next_of("drain")
        await wired.clock.until_asleep(waits.SESSION_DRAIN)

        wired.clock.advance(5.0)
        result = await node.next_of("result")
        deregistered = await node.next_of("deregister")
        node.end()

        assert seen == []
        assert result.result.failure.detail_code == DRAIN_TIMEOUT
        assert deregistered.deregister.reg_id == s.REG
        assert await running.outcome() is None


@async_test
async def test_a_drained_nobody_asked_for_is_a_violation_of_the_protocol() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)

        node.send(s.drained())

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.VIOLATED


# ---- what the node must say


@async_test
async def test_the_first_frame_of_a_session_must_be_a_welcome() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)

        node.send(s.registered())

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert isinstance(error.cause, SessionViolation)
        assert error.cause.kind is SessionViolationKind.FIRST_FRAME_NOT_WELCOME


@async_test
async def test_the_node_welcomes_a_session_once() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")

        node.send(s.welcome())

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert isinstance(error.cause, SessionViolation)
        assert error.cause.kind is SessionViolationKind.WELCOME_TWICE


@async_test
async def test_a_registration_the_node_refuses_ends_the_responder_with_the_reason() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running = run(wired, responder(wired))
        node = await accepted(wired)
        node.send(s.welcome())
        await node.next_of("register")

        node.send(s.register_failed(violations=["the contract differs", "an op is missing"]))

        error = await running.outcome()
        assert isinstance(error, ServeError)
        assert error.fault is ServeFault.REGISTRATION_REFUSED
        assert error.violations == ("the contract differs", "an op is missing")
        assert str(error) == (
            "the node refused the registration INCOMPATIBLE_CONTRACT: "
            "the contract differs, an op is missing"
        )


@async_test
async def test_the_session_is_re_authenticated_once_the_token_of_the_client_was_renewed() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired)
        await wired.clock.until_asleep(waits.SESSION_HEARTBEAT)

        wired.gateway.renew_token()
        wired.clock.advance(10.0)
        await node.next_of("heartbeat")
        reauth = await node.next_of("reauth")

        assert reauth == frames.reauth("tok-2")
        await running.abandon()


# ---- streams


def channel_invocation(payload: bytes) -> pb.SessionServerFrame:
    frame = s.invocation(op=STREAM_OP, pattern=pb.CHANNEL, payload=payload)
    frame.invocation.initial_credits = 4
    frame.invocation.initial_credit_bytes = 100
    return frame


@async_test
async def test_a_channel_is_served_item_by_item_and_its_result_follows_the_last_item() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        running, node = await registered(wired, responder(wired, serving(shouting())))

        node.send(channel_invocation(b"first"))
        node.send(s.item(seq=2, payload=b"second"))
        node.send(s.half_close(seq=3))
        written: list[pb.SessionClientFrame] = []
        granted: list[pb.SessionClientFrame] = []
        result = await node.next()
        while result.WhichOneof("frame") != "result":
            (written if result.WhichOneof("frame") == "item" else granted).append(result)
            result = await node.next()

        assert [(frame.item.seq, frame.item.payload) for frame in written] == [
            (1, b"FIRST"),
            (2, b"SECOND"),
        ]
        assert (
            sum(frame.stream_credits.items for frame in granted),
            sum(frame.stream_credits.bytes for frame in granted),
        ) == (2, 11)
        assert result.result.payload == b""
        await running.abandon()


@async_test
async def test_the_end_of_a_stream_stops_the_handler_with_the_outcome_the_node_gave() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        seen: list[Cancelled] = []
        started = asyncio.Event()

        async def waiting(ctx: Ctx, _request: bytes, _items: object, _out: object) -> Handled:
            started.set()
            seen.append(await ctx.cancelled())
            return CancelReported()

        handlers = serving(Handler.channel(STREAM_OP, waiting))
        running, node = await registered(wired, responder(wired, handlers))
        node.send(channel_invocation(b"first"))
        await bounded("the handler", started.wait())

        node.send(s.stream_end(code=pb.STREAM_INTERRUPTED, detail="SEQ_GAP"))
        await node.next_of("result")

        assert seen == [StreamEnded(OutcomeCode.STREAM_INTERRUPTED, "SEQ_GAP")]
        await running.abandon()


@async_test
async def test_a_session_that_was_lost_stops_the_streams_it_carried() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        seen: list[Cancelled] = []
        started = asyncio.Event()

        async def waiting(ctx: Ctx, _request: bytes, _items: object, _out: object) -> Handled:
            started.set()
            seen.append(await ctx.cancelled())
            return CancelReported()

        handlers = serving(Handler.channel(STREAM_OP, waiting))
        running, node = await registered(wired, responder(wired, handlers))
        node.send(channel_invocation(b"first"))
        await bounded("the handler", started.wait())

        node.end(14, "going away")
        await eventually("the handler to be told", lambda: seen == [SessionLost()])
        await running.abandon()
