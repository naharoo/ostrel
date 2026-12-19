"""The attempts a responder is running or still owes the node a result for: their handlers, the
signals that stop them, the results waiting to be delivered and the progress waiting to be sent.

An attempt stays here until the node says it is over, which is later than the handler returning:
the node keeps its lease alive through the heartbeats that list it, and an attempt whose result
nobody accepted is delivered again.
"""

from __future__ import annotations

import asyncio
import enum
import functools
import logging
from collections import deque
from dataclasses import dataclass
from typing import TYPE_CHECKING

from opentelemetry import trace

from ostrel.propagation import handling, in_handling
from ostrel.responder.cancelled import (
    DeadlinePassed,
    DrainTimeout,
    Gone,
    Requested,
    SessionLost,
    StreamEnded,
)
from ostrel.responder.ctx import Ctx, ProgressSlot
from ostrel.responder.handled import (
    CancelReported,
    DeclaredReply,
    Handled,
    Response,
    Undeclared,
)
from ostrel.responder.pattern import StreamKind
from ostrel.responder.reported import Failed, Reported, reported_of
from ostrel.responder.signal import Signal
from ostrel.responder.stop import Stop
from ostrel.responder.stream import Port, RawIncoming, RawSender
from ostrel.timing import Moment
from ostrel.waits import HANDLER_DEADLINE

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from opentelemetry.trace import Tracer

    from ostrel.responder.cancelled import Cancelled
    from ostrel.responder.ctx import Progress
    from ostrel.responder.frames import Invoked
    from ostrel.responder.handlers import Handler
    from ostrel.responder.ids import AttemptRef
    from ostrel.responder.stream import Outbound
    from ostrel.timing import Time

PROGRESS_GAP = 1.0
"""The shortest time between two progress reports of one attempt, in seconds."""

RESEND_FLOOR = 0.1
"""The shortest a result the node asked for again waits, in seconds."""

DEFAULT_RESEND_CAP = 10.0
_LOG = logging.getLogger("ostrel.responder")


class AttemptsError(Exception):
    def __init__(self, attempt: AttemptRef) -> None:
        super().__init__(f"the attempt {attempt} is already running")
        self.attempt = attempt


@dataclass(frozen=True)
class Ack:
    """What a node answered a result with."""

    accepted: bool
    retry: bool


class Acknowledged(enum.Enum):
    """What an acknowledgement did to the attempt it was about."""

    ACCEPTED = enum.auto()
    REFUSED = enum.auto()
    SEND_AGAIN = enum.auto()
    UNKNOWN = enum.auto()
    """The attempt is none whose result was sent, so nothing changed."""


class _Phase(enum.Enum):
    RUNNING = enum.auto()
    HELD = enum.auto()
    """The handler returned its cancellation after a deadline only this runtime noticed. The node
    has not asked the attempt to stop, so an ack would end the call as an unrequested cancel: the
    attempt stays in flight, its lease kept alive by the heartbeats, until the node asks it to stop
    or says it is gone."""
    REPORTED = enum.auto()


class _Delivery(enum.Enum):
    DUE = enum.auto()
    """To be sent at the next opportunity."""
    AWAITING = enum.auto()
    """Sent, and not acknowledged yet."""
    RETRY = enum.auto()
    """The node asked for it again: it is sent again when its backoff ends, which the heartbeat
    does not shorten."""


@dataclass
class _Entry:
    stop: Stop
    progress: ProgressSlot
    phase: _Phase
    task: asyncio.Task[Handled] | None = None
    port: Port | None = None
    """The channels of a streaming attempt."""
    last_progress_sent: Moment | None = None
    cancel_asked: bool = False
    """Whether the node asked the attempt to stop, which the handler's stop reason may not say when
    this runtime's deadline came first."""
    reported: Reported | None = None
    delivery: _Delivery = _Delivery.DUE
    retry_due: Moment | None = None
    resends: int = 0
    """How many times the node asked for the result again since it was first sent, or since the
    Session began."""


def failure_of(handled: Handled) -> str | None:
    """Why the span of a handler that answered is an error, if it is one."""
    if isinstance(handled, Response):
        return None
    if isinstance(handled, DeclaredReply):
        return "the handler answered with a declared error"
    if isinstance(handled, Undeclared):
        return "the handler failed with an error the op does not declare"
    return "the handler stopped because its call was cancelled"


async def _run_until_deadline(
    running: Awaitable[Handled], stop: Stop, left: float | None, time: Time
) -> Handled:
    """Runs the handler, and tells it its deadline passed when the time its node said the attempt
    had left has passed on this runtime's monotonic clock. Without a time left the handler is left
    to the node's stop notice. A handler is never stopped by force for its deadline: the node ends
    the call, and the handler decides how to wind down."""
    if left is None:
        return await running
    if left <= 0:
        stop.set(DeadlinePassed())
        return await running
    work = asyncio.ensure_future(running)
    sleeper = asyncio.ensure_future(time.sleep(HANDLER_DEADLINE, left))
    try:
        await asyncio.wait({work, sleeper}, return_when=asyncio.FIRST_COMPLETED)
        if not work.done():
            stop.set(DeadlinePassed())
        return await work
    finally:
        sleeper.cancel()
        work.cancel()


def resend_backoff(resends: int, cap: float) -> float:
    """How long a result the node has asked for again `resends` times waits to be sent again: the
    floor, doubled each time, never longer than `cap`, the interval of the Session's heartbeat."""
    return min(RESEND_FLOOR * 2 ** min(resends, 20), cap)


def _order(attempt: AttemptRef) -> tuple[str, str, int]:
    """The order attempts are listed in, so that a frame never depends on a hash."""
    return attempt.order()


class Attempts:
    def __init__(self, time: Time, tracer: Tracer | None = None) -> None:
        self._time = time
        self._tracer = tracer if tracer is not None else trace.get_tracer("ostrel-sdk")
        self._running: dict[AttemptRef, _Entry] = {}
        self._tasks: dict[asyncio.Task[Handled], AttemptRef] = {}
        self._orphans: set[asyncio.Task[Handled]] = set()
        self._ready: deque[AttemptRef] = deque()
        self._ended = Signal()
        self._progress_wake = Signal()
        self._resend_cap = DEFAULT_RESEND_CAP

    def progress_wake(self) -> Signal:
        """What wakes the session when an attempt has progress to send."""
        return self._progress_wake

    def is_empty(self) -> bool:
        return not self._running

    def _entry(self, phase: _Phase) -> _Entry:
        return _Entry(Stop(), ProgressSlot(self._progress_wake), phase)

    def start(self, invoked: Invoked, handler: Handler) -> None:
        """Starts the handler of an invocation, unless the responder already holds that attempt,
        running or not yet acknowledged: that is `AttemptsError`."""
        attempt = invoked.details.attempt
        if attempt in self._running:
            raise AttemptsError(attempt)
        stream = invoked.stream
        if (None if stream is None else stream.kind) != handler.stream_kind:
            self.report_unrunnable(attempt, Failed.WRONG_PATTERN)
            return
        entry = self._entry(_Phase.RUNNING)
        ctx = Ctx(invoked.details, entry.stop, entry.progress)
        context = handling(invoked.op, attempt.call_id, invoked.trace, self._tracer)
        run = functools.partial(handler.run, ctx, invoked.payload)
        if stream is not None:
            request, first_item = invoked.payload, None
            if stream.kind is not StreamKind.REQUEST_STREAM:
                request = b""
                first_item = invoked.payload if stream.first_item_carried else None
            port = Port(stream, first_item, entry.stop, self._progress_wake)
            entry.port = port
            run = functools.partial(handler.run, ctx, request, RawIncoming(port), RawSender(port))
        task = asyncio.ensure_future(
            _run_until_deadline(
                in_handling(context, run, failure_of), entry.stop, invoked.time_left, self._time
            )
        )
        entry.task = task
        self._tasks[task] = attempt
        task.add_done_callback(lambda _task: self._ended.notify())
        self._running[attempt] = entry

    def _port_of(self, attempt: AttemptRef) -> Port | None:
        entry = self._running.get(attempt)
        port = None if entry is None else entry.port
        if port is None:
            _LOG.debug("a frame of a stream came for an attempt that has no stream")
        return port

    def stream_item(self, attempt: AttemptRef, seq: int, payload: bytes) -> None:
        """An item the caller sent on the stream of an attempt."""
        port = self._port_of(attempt)
        if port is not None:
            port.item(seq, payload)

    def stream_credits(self, attempt: AttemptRef, items: int, size: int) -> None:
        """What the caller granted the stream of an attempt."""
        port = self._port_of(attempt)
        if port is not None:
            port.credits(items, size)

    def stream_half_close(self, attempt: AttemptRef, seq: int) -> None:
        """The caller sent nothing more on the stream of an attempt."""
        port = self._port_of(attempt)
        if port is not None:
            port.half_close(seq)

    def _ports(self) -> list[tuple[AttemptRef, Port]]:
        """The streaming attempts, in a stable order."""
        ports = [(attempt, entry.port) for attempt, entry in self._running.items() if entry.port]
        return sorted(ports, key=lambda held: _order(held[0]))

    def take_stream_frames(self, room: int) -> list[tuple[AttemptRef, Outbound]]:
        """At most `room` stream frames the attempts owe the node, each attempt's in the order they
        are due."""
        due: list[tuple[AttemptRef, Outbound]] = []
        for attempt, port in self._ports():
            due.extend((attempt, frame) for frame in port.take_outbound(room - len(due)))
        return due

    def has_stream_backlog(self) -> bool:
        """Whether stream frames wait to be written."""
        return any(port.has_outbound() for _attempt, port in self._ports())

    def abort_streams(self) -> None:
        """The Session that carried the streams is lost: their handlers are stopped, their
        channels closed and their attempts forgotten, so that none is resumed or heard of
        again."""
        for attempt, _port in self._ports():
            entry = self._running.pop(attempt)
            entry.stop.set(SessionLost())
            self._release(entry)

    def report_unrunnable(self, attempt: AttemptRef, failed: Failed) -> None:
        """Records an attempt no handler can run, as the failure it is, to be reported like any
        other result."""
        if attempt in self._running:
            raise AttemptsError(attempt)
        entry = self._entry(_Phase.REPORTED)
        entry.reported = failed
        self._running[attempt] = entry

    def _sweep(self) -> None:
        for task in [task for task in self._tasks if task.done()]:
            attempt = self._finished(task)
            if attempt is not None:
                self._ready.append(attempt)

    def collect(self) -> list[AttemptRef]:
        """The attempts whose handlers finished since the last call, now with a result due."""
        self._sweep()
        collected = [attempt for attempt in self._ready if attempt in self._running]
        self._ready.clear()
        return collected

    async def finish_next(self) -> AttemptRef:
        """Waits until a handler finishes and records its result, which is then due. An attempt the
        node already forgot is not reported: its handler finished into nothing."""
        while True:
            self._sweep()
            while self._ready:
                attempt = self._ready.popleft()
                if attempt in self._running:
                    return attempt
            await self._ended.wait()

    def _finished(self, task: asyncio.Task[Handled]) -> AttemptRef | None:
        attempt = self._tasks.pop(task)
        if task.cancelled():
            return None
        error = task.exception()
        if error is None:
            handled = task.result()
            if isinstance(handled, Undeclared):
                _LOG.error(
                    "a handler of the call %s failed with an error the op does not declare: %s",
                    attempt.call_id,
                    handled.description,
                )
            reported: Reported = reported_of(handled)
        else:
            _LOG.error(
                "a handler of the call %s panicked: %s",
                attempt.call_id,
                error,
                exc_info=error,
            )
            reported = Failed.PANICKED
        entry = self._running.get(attempt)
        if entry is None or entry.phase is not _Phase.RUNNING:
            return None
        if (
            isinstance(reported, CancelReported)
            and not entry.cancel_asked
            and isinstance(entry.stop.reason, DeadlinePassed)
        ):
            entry.phase = _Phase.HELD
            return None
        entry.phase = _Phase.REPORTED
        entry.reported = reported
        entry.delivery = _Delivery.DUE
        return attempt

    def due_results(self) -> list[tuple[AttemptRef, Reported]]:
        """The results to send now, each of which then waits for its acknowledgement."""
        due: list[tuple[AttemptRef, Reported]] = []
        for attempt, entry in self._running.items():
            if entry.port is not None and entry.port.has_outbound():
                continue
            if (
                entry.phase is _Phase.REPORTED
                and entry.delivery is _Delivery.DUE
                and entry.reported is not None
            ):
                entry.delivery = _Delivery.AWAITING
                due.append((attempt, entry.reported))
        return sorted(due, key=lambda result: _order(result[0]))

    def acknowledged(self, attempt: AttemptRef, ack: Ack) -> Acknowledged:
        entry = self._running.get(attempt)
        if entry is None or entry.phase is not _Phase.REPORTED:
            return Acknowledged.UNKNOWN
        if not ack.accepted and ack.retry:
            now = self._time.now()
            entry.delivery = _Delivery.RETRY
            entry.retry_due = Moment(now + resend_backoff(entry.resends, self._resend_cap))
            entry.resends += 1
            return Acknowledged.SEND_AGAIN
        del self._running[attempt]
        return Acknowledged.ACCEPTED if ack.accepted else Acknowledged.REFUSED

    def resend_within(self, cap: float) -> None:
        """Keeps the backoff of a result the node asks for again within `cap`, which is the
        interval of the Session's heartbeat."""
        self._resend_cap = cap

    def next_retry_due(self) -> Moment | None:
        """When the earliest result the node asked for again is due."""
        moments = [
            entry.retry_due
            for entry in self._running.values()
            if entry.delivery is _Delivery.RETRY
            and entry.retry_due is not None
            and entry.phase is _Phase.REPORTED
        ]
        return min(moments, default=None)

    def retry_due(self, now: Moment) -> None:
        """Makes due the results the node asked for again whose backoff has passed at `now`."""
        for entry in self._running.values():
            if (
                entry.phase is _Phase.REPORTED
                and entry.delivery is _Delivery.RETRY
                and entry.retry_due is not None
                and entry.retry_due <= now
            ):
                entry.delivery = _Delivery.DUE

    def resend_all(self) -> None:
        """Makes due every result the node did not accept yet, for a node that never saw them."""
        for entry in self._running.values():
            if entry.phase is _Phase.REPORTED:
                entry.delivery = _Delivery.DUE
                entry.resends = 0

    def stop(self, attempt: AttemptRef, why: Cancelled) -> None:
        """Tells the handler of an attempt why it is being stopped. The first reason is the one it
        keeps, but a cancel the node asked for is remembered whichever came first, and releases a
        cancellation the handler already returned and the attempt held."""
        entry = self._running.get(attempt)
        if entry is None:
            return
        if isinstance(why, Requested | StreamEnded):
            entry.cancel_asked = True
            if entry.phase is _Phase.HELD:
                entry.phase = _Phase.REPORTED
                entry.reported = CancelReported()
                entry.delivery = _Delivery.DUE
        entry.stop.set(why)

    def gone(self, attempt: AttemptRef) -> None:
        """The node holds the attempt no more: its handler is told, its result is never sent and
        its credit is free at once, whether or not the handler has stopped."""
        entry = self._running.pop(attempt, None)
        if entry is None:
            return
        entry.stop.set(Gone())
        self._release(entry)

    def _release(self, entry: _Entry) -> None:
        """Lets the handler of an attempt that is forgotten finish into nothing."""
        task = entry.task
        if task is not None and task in self._tasks:
            del self._tasks[task]
            self._orphans.add(task)
            task.add_done_callback(self._orphan_ended)

    def _orphan_ended(self, task: asyncio.Task[Handled]) -> None:
        self._orphans.discard(task)
        if not task.cancelled():
            task.exception()

    def in_flight(self) -> list[AttemptRef]:
        """The attempts the node should hear the responder still holds, in a stable order."""
        return sorted(self._running, key=_order)

    def stop_for_drain(self, owned: Callable[[AttemptRef], bool]) -> None:
        """The drain timeout passed for the attempts `owned` selects: every handler of theirs still
        running is stopped for good and its attempt reported as failed."""
        self._sweep()
        for attempt, entry in self._running.items():
            if entry.phase in (_Phase.RUNNING, _Phase.HELD) and owned(attempt):
                entry.stop.set(DrainTimeout())
                entry.phase = _Phase.REPORTED
                entry.reported = Failed.DRAIN_TIMEOUT
                entry.delivery = _Delivery.DUE
                assert entry.task is not None  # noqa: S101
                entry.task.cancel()

    def due_progress(self, now: Moment) -> list[tuple[AttemptRef, Progress]]:
        """The progress to send now: at most one report per attempt, and only when the attempt's
        last was sent `PROGRESS_GAP` ago."""
        due: list[tuple[AttemptRef, Progress]] = []
        for attempt, entry in self._running.items():
            sent = entry.last_progress_sent
            allowed = sent is None or now - sent >= PROGRESS_GAP
            if entry.phase is _Phase.RUNNING and allowed:
                progress = entry.progress.take()
                if progress is not None:
                    entry.last_progress_sent = now
                    due.append((attempt, progress))
        return sorted(due, key=lambda report: _order(report[0]))

    def next_progress_due(self, now: Moment) -> Moment | None:
        """When the earliest report that is waiting may be sent."""
        moments = [
            now
            if entry.last_progress_sent is None
            else Moment(entry.last_progress_sent + PROGRESS_GAP)
            for entry in self._running.values()
            if entry.phase is _Phase.RUNNING and entry.progress.is_waiting()
        ]
        return min(moments, default=None)
