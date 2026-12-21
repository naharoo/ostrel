"""The clock the driver fills the time seam of the SDK with.

It stands still until it is advanced, says which timers are asleep, and counts, per timer name,
the waits that began and ended.
"""

from __future__ import annotations

import asyncio
from collections import Counter
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

from ostrel import Moment, Time
from ostrel.timing import NANOSECONDS

if TYPE_CHECKING:
    from collections.abc import Callable, Generator

    from ostrel import Wait

WALL_START = 1_893_456_000.0
"""2030-01-01T00:00:00Z, so that a scenario names the deadlines it sends."""


@dataclass
class _Sleeper:
    identity: int
    wait: str
    until: int
    woken: asyncio.Future[None]


class ManualClock:
    """A clock that moves only when `advance` moves it."""

    def __init__(self) -> None:
        self._nanoseconds = 0
        self._next = 0
        self._asleep: dict[int, _Sleeper] = {}
        self._woken: set[int] = set()
        self._began: Counter[str] = Counter()
        self._ended: Counter[str] = Counter()
        self._polled_since_advance: Counter[str] = Counter()
        self._watchers: list[asyncio.Future[None]] = []

    def time(self) -> Time:
        """The handle the SDK reads this clock through."""
        return Time(self)

    def now(self) -> Moment:
        return Moment(self._nanoseconds)

    def wall(self) -> float:
        return WALL_START + self._nanoseconds / NANOSECONDS

    def elapsed_ms(self) -> int:
        return self._nanoseconds // 1_000_000

    def sleep_until(self, wait: Wait, until: Moment) -> _Timer:
        return _Timer(self, wait.name, until.nanoseconds)

    async def advance(self, milliseconds: int) -> None:
        """Moves the clock, wakes the timers it reaches and returns once each has ended or been
        dropped."""
        self._nanoseconds += milliseconds * 1_000_000
        self._polled_since_advance.clear()
        reached = [
            sleeper for sleeper in self._asleep.values() if sleeper.until <= self._nanoseconds
        ]
        for sleeper in reached:
            del self._asleep[sleeper.identity]
            self._woken.add(sleeper.identity)
        self._changed()
        for sleeper in reached:
            if not sleeper.woken.done():
                sleeper.woken.set_result(None)
        woken = {sleeper.identity for sleeper in reached}
        await self._until(lambda: not (woken & self._woken))

    async def settled(self, wait: str, count: int) -> None:
        """Returns once `count` timers named `wait` are asleep, or `count` were polled since the
        last advance and none is asleep.

        The second clause reads the count taken at the first poll and not the one taken at the
        arming: a timer that is armed and not yet asleep would answer it, and the `advance` that
        followed would miss that timer, since an advance wakes what is asleep.
        """

        def done() -> bool:
            asleep = self._asleep_named(wait)
            return asleep >= count or (self._polled_since_advance[wait] >= count and asleep == 0)

        await self._until(done)

    async def begun(self, wait: str, count: int) -> None:
        """Returns once `count` timers named `wait` have begun in all, however each of them ended.

        `settled` answers a question about now — how many are asleep — which a timer that was armed
        and dropped between two reads can answer either way. This counts what has happened, which
        only ever grows, so the answer does not depend on when it is asked.
        """
        await self._until(lambda: self._began[wait] >= count)

    def asleep(self, wait: str) -> int:
        return self._asleep_named(wait)

    def began(self, wait: str) -> int:
        return self._began[wait]

    def ended(self, wait: str) -> int:
        return self._ended[wait]

    def waits(self) -> dict[str, dict[str, int]]:
        asleep: Counter[str] = Counter(sleeper.wait for sleeper in self._asleep.values())
        return {"asleep": dict(asleep), "began": dict(self._began), "ended": dict(self._ended)}

    def watching(self) -> int:
        """How many answers are waiting on this clock to change.

        A test that must arm a timer while an ask is already waiting orders on this rather than on a
        yield of the loop, which would let the test pass by reading the count after the fact.
        """
        return len(self._watchers)

    def _asleep_named(self, wait: str) -> int:
        return sum(1 for sleeper in self._asleep.values() if sleeper.wait == wait)

    async def _until(self, condition: Callable[[], bool]) -> None:
        while not condition():
            changed: asyncio.Future[None] = asyncio.get_running_loop().create_future()
            self._watchers.append(changed)
            await changed

    def _changed(self) -> None:
        watchers, self._watchers = self._watchers, []
        for watcher in watchers:
            if not watcher.done():
                watcher.set_result(None)


class _Timer:
    """A wait counted as begun where it is armed, then registered and polled once it is awaited.

    Two counts, because one number cannot answer both questions. `began` is the SDK having
    decided to arm a timer, counted here at the decision: an executor reaches the arming when
    it gets round to it, so a count taken at the first poll moves with its scheduling.
    `polled_since_advance` is counted at the first poll, because what reads it asks whether an
    advance would find the timer, and only a polled timer is asleep or ended. The arming
    notifies the clock's watchers in the same step, because a timer that is never awaited makes
    nothing else happen to wake them.
    """

    def __init__(self, clock: ManualClock, wait: str, until: int) -> None:
        self._clock = clock
        self._wait = wait
        self._until = until
        clock._began[wait] += 1
        clock._changed()

    def __await__(self) -> Generator[Any, None, None]:
        return self._run().__await__()

    async def _run(self) -> None:
        clock = self._clock
        clock._polled_since_advance[self._wait] += 1
        if self._until > clock._nanoseconds:
            woken: asyncio.Future[None] = asyncio.get_running_loop().create_future()
            identity = clock._next
            clock._next += 1
            clock._asleep[identity] = _Sleeper(identity, self._wait, self._until, woken)
            clock._changed()
            try:
                await woken
            finally:
                clock._asleep.pop(identity, None)
                clock._woken.discard(identity)
                clock._changed()
        clock._ended[self._wait] += 1
        clock._changed()
