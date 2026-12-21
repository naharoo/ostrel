"""A time source whose moments move only when a test moves them, and that says what is asleep."""

from __future__ import annotations

import asyncio
from collections import Counter
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

from ostrel.timing import NANOSECONDS, Moment
from support.aio import bounded

if TYPE_CHECKING:
    from collections.abc import Callable, Generator

    from ostrel.timing import Wait

WALL_START = 1_767_225_600.0


@dataclass
class _Sleeper:
    wait: str
    until: Moment
    woken: asyncio.Future[None]


class ManualTime:
    """The source of a `Time` a test owns: its clock stands still between the moves of the test."""

    def __init__(self, *, wall_start: float = WALL_START) -> None:
        self._moment = Moment(0)
        self._wall_start = wall_start
        self._sleepers: list[_Sleeper] = []
        self._started: Counter[str] = Counter()
        self._ended: Counter[str] = Counter()
        self._watchers: list[asyncio.Future[None]] = []

    def now(self) -> Moment:
        return self._moment

    def wall(self) -> float:
        return self._wall_start + self._moment.nanoseconds / NANOSECONDS

    def sleep_until(self, wait: Wait, until: Moment) -> _Pending:
        return _Pending(self, wait.name, until)

    def advance(self, by: float) -> None:
        """Moves the clock `by` seconds and wakes every sleeper whose moment has come."""
        self._moment = self._moment + by
        for sleeper in list(self._sleepers):
            if sleeper.until <= self._moment and not sleeper.woken.done():
                sleeper.woken.set_result(None)

    def asleep(self, wait: Wait) -> int:
        """How many waits named `wait` are asleep now: not yet woken by the clock reaching them."""
        return sum(
            1
            for sleeper in self._sleepers
            if sleeper.wait == wait.name and not sleeper.woken.done()
        )

    def started(self, wait: Wait) -> int:
        """How many waits named `wait` were first polled."""
        return self._started[wait.name]

    def ended(self, wait: Wait) -> int:
        """How many waits named `wait` ran to their end."""
        return self._ended[wait.name]

    async def until_asleep(self, wait: Wait, count: int = 1) -> None:
        """Returns once `count` waits named `wait` are asleep."""
        await bounded(
            f"{count} wait(s) named {wait.name} to be asleep",
            self._until(lambda: self.asleep(wait) >= count),
        )

    async def until_started(self, wait: Wait, count: int = 1) -> None:
        """Returns once `count` waits named `wait` were first polled."""
        await bounded(
            f"{count} wait(s) named {wait.name} to start",
            self._until(lambda: self._started[wait.name] >= count),
        )

    async def until_ended(self, wait: Wait, count: int = 1) -> None:
        """Returns once `count` waits named `wait` ran to their end."""
        await bounded(
            f"{count} wait(s) named {wait.name} to end",
            self._until(lambda: self._ended[wait.name] >= count),
        )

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


class _Pending:
    """A wait nobody has polled yet: nothing is registered or counted before it is first awaited."""

    def __init__(self, source: ManualTime, wait: str, until: Moment) -> None:
        self._source = source
        self._wait = wait
        self._until = until

    def __await__(self) -> Generator[Any, None, None]:
        return self._run().__await__()

    async def _run(self) -> None:
        source = self._source
        source._started[self._wait] += 1
        if self._until > source._moment:
            woken: asyncio.Future[None] = asyncio.get_running_loop().create_future()
            sleeper = _Sleeper(self._wait, self._until, woken)
            source._sleepers.append(sleeper)
            source._changed()
            try:
                await woken
            finally:
                source._sleepers.remove(sleeper)
                source._changed()
        source._ended[self._wait] += 1
        source._changed()
