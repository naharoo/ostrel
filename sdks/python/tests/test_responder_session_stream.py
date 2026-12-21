from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

from ostrel import waits
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import RpcCode
from ostrel.responder.ended import (
    Closed,
    Ended,
    EndedBroken,
    EndedDrained,
    EndedFailed,
    EndedGoAway,
    Rpc,
)
from ostrel.responder.handled import CancelReported, Response
from ostrel.responder.handlers import Handler, Handlers
from ostrel.responder.registration import Draft
from ostrel.responder.registrations import Registrations
from ostrel.responder.serve_error import ServeError, ServeFault
from ostrel.responder.session import Responder, Shutdown, told_by_the_node
from ostrel.transport import Status, StreamBroken, StreamCancelled
from support import session_frames as s
from support.aio import async_test, bounded, eventually
from support.attempt_kit import STREAM_OP
from support.fake_stream import FakeStream
from support.handlers_kit import CREATE, DESCRIPTOR, HASH, unary
from support.peer import ScriptedPeer
from support.wired import Wired

if TYPE_CHECKING:
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.handled import Handled
    from ostrel.responder.stream import RawIncoming, RawSender


async def waiting_for_a_stop(ctx: Ctx, _payload: bytes) -> Handled:
    await ctx.cancelled()
    return CancelReported()


class Session:
    """A responder carrying one Session over a stream the test holds both ends of."""

    def __init__(self, wired: Wired, handler: Handler, *, drain_timeout: float = 30.0) -> None:
        self.wired = wired
        self.stream = FakeStream()
        entries = Handlers(content_hash=HASH, descriptor_set=DESCRIPTOR, entries=[handler])
        draft = Draft(group="orders", capacity=2, drain_timeout=drain_timeout)
        self.responder = Responder(wired.gateway, Registrations.of([(draft, entries)]), None)
        self.release = asyncio.Event()
        self.shutdown = Shutdown(asyncio.ensure_future(self._released()), drain_timeout, wired.time)
        self.task: asyncio.Task[Ended] = asyncio.ensure_future(
            self.responder.serve_session(
                self.stream.as_call_stream(), resuming=False, shutdown=self.shutdown
            )
        )

    async def _released(self) -> None:
        await self.release.wait()

    async def registered(self) -> None:
        self.stream.feed(s.welcome())
        await eventually("the register", lambda: "register" in self.stream.kinds())
        self.stream.feed(s.registered())
        await eventually("the grant", lambda: "grant" in self.stream.kinds())

    async def drained(self) -> None:
        """The responder shuts down, and the node answers its drain."""
        self.release.set()
        await eventually("the drain", lambda: "drain" in self.stream.kinds())
        self.stream.feed(s.drained())

    async def ended(self) -> Ended:
        return await bounded("the end of the session", self.task)


def idle() -> Handler:
    return Handler.unary(CREATE, waiting_for_a_stop)


def test_a_stream_that_ended_without_a_status_is_a_closed_one() -> None:
    assert isinstance(told_by_the_node(FakeStream().as_call_stream()), Closed)


def test_the_status_a_stream_ended_with_is_what_the_session_ended_with() -> None:
    stream = FakeStream()
    stream.status = Status(RpcCode.UNAVAILABLE.value, "gone")

    broken = told_by_the_node(stream.as_call_stream())

    assert isinstance(broken, Rpc)
    assert (broken.code, broken.message) == (RpcCode.UNAVAILABLE, "gone")


@async_test
async def test_a_stream_the_node_closed_without_a_status_ends_the_session_as_closed() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()

        session.stream.close_without_status()
        ended = await session.ended()

        assert isinstance(ended, EndedBroken)
        assert isinstance(ended.broken, Closed)
        assert session.stream.cancelled


@async_test
async def test_a_responder_that_drained_cancels_a_stream_the_node_does_not_end() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        session = Session(wired, idle())
        await session.registered()
        await session.drained()
        await eventually("the deregistration", lambda: "deregister" in session.stream.kinds())
        await eventually("the wait for the end", lambda: session.stream.readers == 1)
        await wired.clock.until_asleep(waits.SESSION_SETTLE)

        wired.clock.advance(2.0)

        assert isinstance(await session.ended(), EndedDrained)
        assert session.stream.cancelled


@async_test
async def test_a_responder_that_drained_waits_for_the_node_to_end_the_stream() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()
        await session.drained()
        await eventually("the deregistration", lambda: "deregister" in session.stream.kinds())

        session.stream.feed(s.reauth_ok())
        session.stream.close_without_status()

        assert isinstance(await session.ended(), EndedDrained)
        assert not session.stream.cancelled


@async_test
async def test_a_responder_that_drained_does_not_wait_on_a_stream_that_failed() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()
        await session.drained()
        await eventually("the deregistration", lambda: "deregister" in session.stream.kinds())

        session.stream.fail_reads(StreamCancelled("reset"))

        assert isinstance(await session.ended(), EndedDrained)
        assert not session.stream.cancelled


@async_test
async def test_a_node_that_stopped_reading_does_not_hold_up_the_end_of_the_session() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        session = Session(wired, idle())
        session.stream.block_after = 2
        await session.registered()
        session.release.set()
        await eventually("the drain to be taken", lambda: session.stream.attempted == 3)
        session.stream.feed(s.drained())
        await wired.clock.until_asleep(waits.SESSION_SETTLE)

        wired.clock.advance(2.0)

        assert isinstance(await session.ended(), EndedDrained)
        assert session.stream.cancelled


@async_test
async def test_a_drain_whose_deregistration_cannot_be_written_ends_the_session_as_closed() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()
        session.stream.fail_writes = True
        session.release.set()
        await eventually("the failed write", lambda: session.stream.failed_writes == 1)

        session.stream.feed(s.drained())

        ended = await session.ended()
        assert isinstance(ended, EndedBroken)
        assert isinstance(ended.broken, Closed)


@async_test
async def test_a_handler_stopped_at_the_drain_timeout_on_a_closed_link_ends_the_session() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        session = Session(wired, idle(), drain_timeout=5.0)
        await session.registered()
        session.stream.feed(s.invocation())
        await eventually("the attempt", session.responder.has_attempts)
        session.stream.fail_writes = True
        session.release.set()
        await eventually("the failed write", lambda: session.stream.failed_writes == 1)
        await wired.clock.until_asleep(waits.SESSION_DRAIN)

        wired.clock.advance(5.0)

        ended = await session.ended()
        assert isinstance(ended, EndedBroken)
        assert isinstance(ended.broken, Closed)


@async_test
async def test_stream_items_wait_for_room_in_the_link_a_node_that_stopped_reading_leaves() -> None:
    async with ScriptedPeer.listen() as peer:
        wired = Wired(peer)
        sent = 400

        async def many(_ctx: Ctx, _request: bytes, _items: RawIncoming, out: RawSender) -> Handled:
            for _ in range(sent):
                await out.send(b"x")
            return Response(b"")

        session = Session(wired, Handler.channel(STREAM_OP, many))
        session.stream.block_after = 2
        await session.registered()
        invocation = s.invocation(op=STREAM_OP, pattern=pb.CHANNEL, payload=b"")
        invocation.invocation.initial_credits = 1000
        invocation.invocation.initial_credit_bytes = 10**6
        session.stream.feed(invocation)
        await eventually("the link to take its fill", lambda: session.stream.attempted == 3)
        await eventually("the handler to end", session.responder.attempts.has_stream_backlog)

        session.stream.release_writes()

        await eventually("every item", lambda: session.stream.kinds().count("item") == sent)
        session.stream.close_without_status()
        await session.ended()


@async_test
async def test_a_registration_refused_after_the_node_stopped_reading_still_ends_the_responder() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), unary(CREATE))
        await session.registered()
        session.stream.fail_writes = True
        session.stream.feed(s.invocation(payload=b"x"))
        await eventually("the failed write", lambda: session.stream.failed_writes == 1)

        session.stream.feed(s.register_failed(violations=["no"]))

        ended = await session.ended()
        assert isinstance(ended, EndedFailed)
        assert isinstance(ended.error, ServeError)
        assert ended.error.fault is ServeFault.REGISTRATION_REFUSED


@async_test
async def test_a_session_ended_by_a_violation_is_reset_and_not_half_closed() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()

        session.stream.feed(s.welcome())

        ended = await session.ended()
        assert isinstance(ended, EndedFailed)
        assert (session.stream.cancelled, session.stream.ended) == (True, False)


@async_test
async def test_a_session_ended_by_a_refused_registration_is_reset_and_not_half_closed() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        session.stream.feed(s.welcome())
        await eventually("the register", lambda: "register" in session.stream.kinds())

        session.stream.feed(s.register_failed(violations=["no"]))

        assert isinstance(await session.ended(), EndedFailed)
        assert (session.stream.cancelled, session.stream.ended) == (True, False)


@async_test
async def test_a_session_the_node_sends_away_is_reset_and_not_half_closed() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()

        session.stream.feed(s.go_away(5.0))

        assert isinstance(await session.ended(), EndedGoAway)
        assert (session.stream.cancelled, session.stream.ended) == (True, False)


@async_test
async def test_a_session_that_drained_is_half_closed_and_not_reset() -> None:
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()
        await session.drained()
        await eventually("the deregistration", lambda: "deregister" in session.stream.kinds())

        session.stream.close_without_status()

        assert isinstance(await session.ended(), EndedDrained)
        assert (session.stream.cancelled, session.stream.ended) == (False, True)


@async_test
async def test_a_connection_that_breaks_under_a_session_ends_it_as_unavailable_and_is_reset() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())
        await session.registered()

        session.stream.fail_reads(StreamBroken("the node closed the connection"))

        ended = await session.ended()
        assert isinstance(ended, EndedBroken)
        assert isinstance(ended.broken, Rpc)
        assert ended.broken.code is RpcCode.UNAVAILABLE
        assert session.stream.cancelled


@async_test
async def test_a_connection_that_breaks_before_the_welcome_ends_the_session_as_unavailable() -> (
    None
):
    async with ScriptedPeer.listen() as peer:
        session = Session(Wired(peer), idle())

        session.stream.fail_reads(StreamBroken("the node closed the connection"))

        ended = await session.ended()
        assert isinstance(ended, EndedBroken)
        assert isinstance(ended.broken, Rpc)
        assert ended.broken.code is RpcCode.UNAVAILABLE
