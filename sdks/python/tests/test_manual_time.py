"""The double the other tests order time with must itself behave as a clock a test can rely on."""

from __future__ import annotations

import asyncio

import pytest

from ostrel.timing import Moment, Wait
from support.aio import async_test, bounded
from support.manual_time import WALL_START, ManualTime

HEARTBEAT = Wait("sdk-session-heartbeat")


@async_test
async def test_a_wait_is_asleep_until_the_clock_reaches_its_moment() -> None:
    clock = ManualTime()
    sleeping = asyncio.ensure_future(clock.sleep_until(HEARTBEAT, (Moment(0) + 10.0)))
    await clock.until_asleep(HEARTBEAT)
    clock.advance(9.5)
    assert clock.asleep(HEARTBEAT) == 1
    assert clock.asleep(HEARTBEAT) == 1
    clock.advance(0.5)
    await bounded("the wait to end", sleeping)
    assert clock.asleep(HEARTBEAT) == 0
    assert clock.ended(HEARTBEAT) == 1


@async_test
async def test_a_wait_nobody_polled_is_counted_nowhere() -> None:
    clock = ManualTime()
    clock.sleep_until(HEARTBEAT, (Moment(0) + 10.0))
    assert (clock.started(HEARTBEAT), clock.asleep(HEARTBEAT), clock.ended(HEARTBEAT)) == (0, 0, 0)


@async_test
async def test_a_wait_for_a_moment_already_passed_ends_at_once() -> None:
    clock = ManualTime()
    await bounded("the wait to end", clock.sleep_until(HEARTBEAT, (Moment(0) + 0.0)))
    assert (clock.started(HEARTBEAT), clock.asleep(HEARTBEAT), clock.ended(HEARTBEAT)) == (1, 0, 1)


@async_test
async def test_a_wait_that_is_cancelled_is_started_and_never_ended() -> None:
    clock = ManualTime()
    sleeping = asyncio.ensure_future(clock.sleep_until(HEARTBEAT, (Moment(0) + 10.0)))
    await clock.until_asleep(HEARTBEAT)
    sleeping.cancel()
    with pytest.raises(asyncio.CancelledError):
        await sleeping
    assert (clock.started(HEARTBEAT), clock.asleep(HEARTBEAT), clock.ended(HEARTBEAT)) == (1, 0, 0)


@async_test
async def test_the_wall_clock_moves_with_the_clock() -> None:
    clock = ManualTime()
    clock.advance(3.0)
    assert clock.wall() == WALL_START + 3.0
    assert clock.now() == Moment(0) + 3.0


@async_test
async def test_waits_of_other_names_are_not_counted_with_it() -> None:
    clock = ManualTime()
    other = Wait("sdk-token-request")
    sleeping = asyncio.ensure_future(clock.sleep_until(other, (Moment(0) + 5.0)))
    await clock.until_asleep(other)
    assert clock.asleep(HEARTBEAT) == 0
    clock.advance(5.0)
    await bounded("the wait to end", sleeping)
    await clock.until_ended(other)


@async_test
async def test_a_wait_that_started_is_counted_even_when_the_clock_has_woken_it() -> None:
    clock = ManualTime()
    first = asyncio.ensure_future(clock.sleep_until(HEARTBEAT, (Moment(0) + 1.0)))
    await clock.until_started(HEARTBEAT)
    clock.advance(1.0)
    await bounded("the wait to end", first)
    second = asyncio.ensure_future(clock.sleep_until(HEARTBEAT, (Moment(0) + 5.0)))
    await clock.until_started(HEARTBEAT, 2)
    assert clock.started(HEARTBEAT) == 2
    second.cancel()
    await asyncio.wait({second})
