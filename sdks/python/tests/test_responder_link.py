from __future__ import annotations

import asyncio
import contextlib

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder.ended import Closed, EndedBroken, EndSession, Stalled
from ostrel.responder.link import CAPACITY, RESERVED, Link
from ostrel.responder.signal import Signal
from ostrel.transport import StreamBroken
from support.aio import async_test, bounded


class Sink:
    """The write side of a stream whose pace the test sets."""

    def __init__(self) -> None:
        self.written: list[bytes] = []
        self.ended = False
        self.cancelled = False
        self.fail: StreamBroken | None = None
        self.gate: asyncio.Event | None = None
        self.progress = asyncio.Event()
        self.calls = 0

    async def write(self, message: bytes, *, last: bool = False) -> None:
        assert not last
        self.calls += 1
        self.progress.set()
        if self.gate is not None:
            await self.gate.wait()
        if self.fail is not None:
            raise self.fail
        self.written.append(message)
        self.progress.set()

    async def end(self) -> None:
        self.ended = True

    def cancel(self) -> None:
        self.cancelled = True

    async def until_written(self, count: int) -> None:
        while len(self.written) < count:
            self.progress.clear()
            await bounded(f"{count} frames written", self.progress.wait())

    async def until_called(self, count: int) -> None:
        """Returns once the writer handed `count` frames to the stream, held at the gate or not."""
        while self.calls < count:
            self.progress.clear()
            await bounded(f"{count} frames handed to the stream", self.progress.wait())


def broken_of(error: EndSession) -> object:
    assert isinstance(error.ended, EndedBroken)
    return error.ended.broken


def drain() -> pb.SessionClientFrame:
    return pb.SessionClientFrame(drain=pb.Drain())


def grant(n: int) -> pb.SessionClientFrame:
    return pb.SessionClientFrame(grant=pb.GrantInvocations(reg_id="r", n=n))


@async_test
async def test_the_frames_written_reach_the_stream_in_the_order_they_were_sent() -> None:
    sink = Sink()
    link = Link(sink)
    link.send(grant(1))
    link.send(grant(2))
    link.send(drain())
    await sink.until_written(3)
    assert [pb.SessionClientFrame.FromString(data) for data in sink.written] == [
        grant(1),
        grant(2),
        drain(),
    ]
    await link.abort()


@async_test
async def test_closing_flushes_what_is_queued_and_then_ends_the_write_side() -> None:
    sink = Sink()
    sink.gate = asyncio.Event()
    link = Link(sink)
    link.send(grant(1))
    link.send(drain())
    closing = asyncio.ensure_future(link.close())
    sink.gate.set()
    await bounded("the close", closing)
    assert len(sink.written) == 2
    assert sink.ended


@async_test
async def test_a_link_that_is_full_is_a_node_that_stopped_reading() -> None:
    sink = Sink()
    sink.gate = asyncio.Event()
    link = Link(sink)
    link.send(grant(0))
    await sink.until_called(1)
    for _ in range(link.room()):
        link.send(drain())
    with pytest.raises(EndSession) as full:
        link.send(drain())
    assert broken_of(full.value) == Stalled()
    sink.gate.set()
    await link.abort()


@async_test
async def test_a_link_whose_stream_failed_is_closed_when_the_responder_next_writes() -> None:
    sink = Sink()
    sink.fail = StreamBroken("the connection failed")
    link = Link(sink)
    link.send(drain())
    await link.close()
    with pytest.raises(EndSession) as closed:
        link.send(drain())
    assert broken_of(closed.value) == Closed()
    await link.abort()


@async_test
async def test_a_link_that_was_closed_takes_no_more_frames() -> None:
    sink = Sink()
    link = Link(sink)
    await link.close()
    with pytest.raises(EndSession) as closed:
        link.send(drain())
    assert broken_of(closed.value) == Closed()


@async_test
async def test_a_stream_that_failed_while_closing_still_ends_the_close() -> None:
    sink = Sink()
    sink.fail = StreamBroken("gone")
    link = Link(sink)
    link.send(drain())
    await bounded("the close", link.close())
    assert not sink.ended


@async_test
async def test_streams_write_what_the_connection_has_not_taken_less_the_room_kept() -> None:
    sink = Sink()
    sink.gate = asyncio.Event()
    link = Link(sink)
    assert link.room_for_streams() == CAPACITY - RESERVED
    link.send(grant(1))
    await sink.until_called(1)
    assert link.room_for_streams() == CAPACITY - RESERVED
    link.send(grant(2))
    assert link.room_for_streams() == CAPACITY - RESERVED - 1
    sink.gate.set()
    await link.abort()


@async_test
async def test_a_link_with_no_room_left_for_streams_says_so_with_none_and_never_a_negative() -> (
    None
):
    sink = Sink()
    sink.gate = asyncio.Event()
    link = Link(sink)
    link.send(grant(0))
    await sink.until_called(1)
    while link.room() > RESERVED - 3:
        link.send(drain())
    assert link.room_for_streams() == 0
    sink.gate.set()
    await link.abort()


class ProbedSignal(Signal):
    """A signal that says when something has parked on it."""

    def __init__(self) -> None:
        super().__init__()
        self.parked = asyncio.Event()

    async def wait(self) -> None:
        self.parked.set()
        await super().wait()


@async_test
async def test_more_room_waits_at_the_room_kept_and_completes_when_one_more_is_taken() -> None:
    sink = Sink()
    sink.gate = asyncio.Event()
    link = Link(sink)
    probe = ProbedSignal()
    link._taken = probe
    link.send(grant(0))
    await sink.until_called(1)
    while link.room() > RESERVED:
        link.send(drain())
    waiting = asyncio.ensure_future(link.more_room())
    await bounded("the wait for room to park", probe.parked.wait())
    assert not waiting.done()
    sink.gate.set()
    await bounded("room for more", waiting)
    assert link.room() > RESERVED
    await link.abort()


def test_the_link_holds_two_hundred_and_fifty_six_frames_and_keeps_a_eighth_of_them_back() -> None:
    assert (CAPACITY, RESERVED) == (256, 32)


@async_test
async def test_more_room_of_a_link_with_room_completes_at_once() -> None:
    link = Link(Sink())
    await bounded("room", link.more_room())
    await link.abort()


@async_test
async def test_aborting_stops_the_writer_and_cancels_the_stream() -> None:
    sink = Sink()
    sink.gate = asyncio.Event()
    link = Link(sink)
    link.send(grant(1))
    await link.abort()
    assert sink.cancelled
    with contextlib.suppress(EndSession):
        link.send(drain())
    assert sink.written == []
