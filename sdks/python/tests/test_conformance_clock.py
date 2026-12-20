from __future__ import annotations

import asyncio

from conformance_driver.clock import WALL_START, ManualClock
from ostrel import waits
from ostrel.timing import Moment
from support.aio import async_test, bounded, eventually


@async_test
async def test_advances_that_sum_to_a_deadline_reach_it() -> None:
    clock = ManualClock()
    time = clock.time()
    sleeping = asyncio.ensure_future(time.sleep_until(waits.SESSION_HEARTBEAT, time.now() + 10.0))
    await clock.settled(waits.SESSION_HEARTBEAT.name, 1)

    await clock.advance(5000)
    await clock.advance(4999)
    assert clock.asleep(waits.SESSION_HEARTBEAT.name) == 1
    await clock.advance(1)

    await bounded("the sleeper", sleeping)
    assert clock.elapsed_ms() == 10_000


@async_test
async def test_a_moment_summed_in_seconds_is_due_once_the_clock_has_moved_that_long() -> None:
    clock = ManualClock()
    await clock.advance(100)
    due = clock.now() + 0.2

    await clock.advance(200)

    assert due == clock.now()


@async_test
async def test_a_moment_a_millisecond_ahead_is_not_due() -> None:
    clock = ManualClock()
    due = clock.now() + 0.301

    await clock.advance(300)

    assert due > clock.now()
    assert clock.now() == Moment(0) + 0.3


@async_test
async def test_the_wall_clock_moves_with_the_milliseconds_advanced() -> None:
    clock = ManualClock()

    await clock.advance(2500)

    assert clock.wall() == WALL_START + 2.5


@async_test
async def test_a_timer_the_sdk_armed_and_nothing_has_polled_has_begun() -> None:
    """`began` counts a timer the SDK decided to arm, at the moment it decided.

    An executor reaches an armed timer when it gets round to it, so a count taken at the first poll
    moves with scheduling and cannot be asserted on. This test is that definition made executable:
    the timer below is constructed and never awaited.
    """
    clock = ManualClock()
    name = waits.SESSION_HEARTBEAT.name

    clock.sleep_until(waits.SESSION_HEARTBEAT, clock.now() + 10.0)

    assert clock.began(name) == 1
    assert clock.asleep(name) == 0
    assert clock.ended(name) == 0


@async_test
async def test_begun_answers_for_a_timer_nothing_has_polled() -> None:
    """A waiter already asking for `began` is answered by the arming itself, with nothing else to
    wake it: the count and the notification are one step."""
    clock = ManualClock()
    asking = asyncio.ensure_future(clock.begun(waits.SESSION_HEARTBEAT.name, 1))
    await eventually("the ask to be waiting", lambda: clock.watching() > 0)

    clock.sleep_until(waits.SESSION_HEARTBEAT, clock.now() + 10.0)

    await bounded("the count of the timers begun", asking)
