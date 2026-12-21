"""The time every timer of the SDK reads.

A monotonic reading, a wall reading and a wait until a moment, behind one handle that defaults
to the runtime's clock and that a program with a clock of its own can replace. A `TimeSource`
is the whole of what a replacement has to say. The SDK reads no clock and starts no timer
anywhere else, so a scenario that moves
a clock it owns moves every timer of a caller or a responder that was given it.
"""

from __future__ import annotations

import asyncio
import time
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, Protocol, TypeVar

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

T = TypeVar("T")

NANOSECONDS = 1_000_000_000
HORIZON = (2**64 - 1) * 1000
"""The latest reading, in nanoseconds: a span of `u64::MAX` microseconds, the largest the wire
holds, so a deadline beyond it is no deadline at all."""


@dataclass(frozen=True, order=True)
class Moment:
    """A monotonic reading: whole nanoseconds since its source started. Only readings of one
    source compare.

    Seconds are turned into nanoseconds once, when they are added, so that every sum after it is
    exact and a clock counting whole units reaches a moment the SDK summed in seconds.
    """

    nanoseconds: int

    def __add__(self, seconds: float) -> Moment:
        ahead = round(min(max(seconds, 0.0) * NANOSECONDS, HORIZON))
        return Moment(min(self.nanoseconds + ahead, HORIZON))

    def __sub__(self, earlier: Moment) -> float:
        """The seconds from `earlier` to this moment, negative if it is before."""
        return (self.nanoseconds - earlier.nanoseconds) / NANOSECONDS


TICK_SKEW = 0.005
"""How late a tick may be woken and still count as on time; a later one has missed its moment."""


class Elapsed(Exception):  # noqa: N818
    """A timer was given up on because its wait came first."""

    def __init__(self) -> None:
        super().__init__("the wait ended before what it bounded did")


@dataclass(frozen=True)
class Wait:
    """The name of a timer, as a time source is told it; the runtime's own are in `ostrel.waits`."""

    name: str


class TimeSource(Protocol):
    """What a replacement of the runtime's clock says."""

    def now(self) -> Moment:
        """The monotonic reading now."""
        ...

    def wall(self) -> float:
        """The wall time now, in seconds since the epoch."""
        ...

    def sleep_until(self, wait: Wait, until: Moment) -> Awaitable[None]:
        """A wait that ends once `now` has reached `until`, and has ended at once if it already has.

        The wait is lazy: nothing is registered with the source, and nothing is announced to whoever
        watches it, before it is first awaited. A source that counts the waits a caller arms counts
        this one where it is armed, not where it is awaited, since what it arms is decided here.
        """
        ...


class _RuntimeSource:
    def __init__(self) -> None:
        self._start = time.monotonic_ns()

    def now(self) -> Moment:
        return Moment(time.monotonic_ns() - self._start)

    def wall(self) -> float:
        return time.time()

    def sleep_until(self, wait: Wait, until: Moment) -> Awaitable[None]:  # noqa: ARG002
        return asyncio.sleep(max(0.0, until - self.now()))


class Time:
    """The time a client and everything made from it reads; copies of a handle share a source."""

    def __init__(self, source: TimeSource, *, wall: Callable[[], float] | None = None) -> None:
        self._source = source
        self._wall = wall

    @classmethod
    def runtime(cls) -> Time:
        """The runtime's clock: the monotonic clock of the process and the system clock."""
        return cls(_RuntimeSource())

    def with_wall(self, wall: Callable[[], float]) -> Time:
        """This time with its wall reading replaced by `wall`."""
        return Time(self._source, wall=wall)

    def now(self) -> Moment:
        """The monotonic reading now."""
        return self._source.now()

    def wall(self) -> float:
        """The wall time now, in seconds since the epoch."""
        return self._wall() if self._wall is not None else self._source.wall()

    def given_wall(self) -> Callable[[], float] | None:
        """The wall reading a renewal of a token is measured by, if one was given."""
        return self._wall

    def sleep(self, wait: Wait, by: float) -> Awaitable[None]:
        """Waits `by` seconds, which ends at once for no time at all."""
        return self.sleep_until(wait, self.now() + by)

    def sleep_until(self, wait: Wait, until: Moment) -> Awaitable[None]:
        """Waits until `until`.

        The wait is asked of the source here and not inside a coroutine of this handle: a caller
        that schedules a wait and is answered by something else first, leaving the wait unstepped,
        has still asked for it, and a source that counts the waits it is asked for must see that.
        """
        return self._source.sleep_until(wait, until)

    async def timeout(self, wait: Wait, limit: float, within: Awaitable[T]) -> T:
        """The answer of `within`, or `Elapsed` when `limit` has passed first.

        The wait is asked for before the answer is read, and an answer that is there is never lost
        to a wait that ended beside it: what decides is whether the answer is there when the race
        ends, which is read after it. Asking only where the answer is missing would ask for fewer
        waits than the other ports, which count a wait where it is asked for.
        """
        task = asyncio.ensure_future(within)
        parts: set[asyncio.Future[Any]] = {task, asyncio.ensure_future(self.sleep(wait, limit))}
        try:
            await asyncio.wait(parts, return_when=asyncio.FIRST_COMPLETED)
            answered = task.done()
        except BaseException:
            _cancelled(parts)
            raise
        # The parts are ended here, with no exception in flight: awaiting while one propagates makes
        # coverage.py lose the lines of the callers that resume after it (coveragepy#2124).
        unfinished = {part for part in parts if not part.done()}
        if unfinished:
            await asyncio.wait(_cancelled(unfinished))
        if answered:
            return task.result()
        raise Elapsed

    def interval_at(self, wait: Wait, first: Moment, period: float) -> Interval:
        """A tick every `period`, the first at `first`, none made up for after a missed one."""
        return Interval(self, wait, first, period)


class Interval:
    """A repeating wait made by `Time.interval_at`."""

    def __init__(self, time: Time, wait: Wait, first: Moment, period: float) -> None:
        self._time = time
        self._wait = wait
        self._next = first
        self._period = period

    async def tick(self) -> None:
        """Completes at the next tick.

        The tick after it is a period after the moment this one was due, so ticks fall at
        `first + k * period` and a late wake does not move the later ones. A tick woken later
        than the skew a runtime allows has missed its moment, and the next one is a whole
        period from the wake.
        """
        due = self._next
        await self._time.sleep_until(self._wait, due)
        now = self._time.now()
        late = now - due > TICK_SKEW
        self._next = (now if late else due) + self._period

    def reset(self) -> None:
        """Makes the next tick a whole period from now."""
        self._next = self._time.now() + self._period


def _cancelled(parts: set[asyncio.Future[Any]]) -> set[asyncio.Future[Any]]:
    for part in parts:
        part.cancel()
    return parts
