from __future__ import annotations

import asyncio

from conformance_driver.clock import ManualClock
from ostrel import waits
from ostrel.timing import Moment
from support.aio import async_test, bounded


@async_test
async def test_advances_that_sum_to_a_deadline_reach_it() -> None:
    clock = ManualClock()
    time = clock.time()
    sleeping = asyncio.ensure_future(
        time.sleep_until(waits.SESSION_HEARTBEAT, Moment(time.now() + 10.0))
    )
    await clock.settled(waits.SESSION_HEARTBEAT.name, 1)

    await clock.advance(5.0)
    await clock.advance(4.999)
    assert clock.asleep(waits.SESSION_HEARTBEAT.name) == 1
    await clock.advance(0.001)

    await bounded("the sleeper", sleeping)
    assert clock.elapsed_ms() == 10_000


@async_test
async def test_a_clock_moved_by_milliseconds_says_the_same_seconds_as_the_sum() -> None:
    clock = ManualClock()

    for _ in range(3):
        await clock.advance(0.1)

    assert float(clock.now()) == 0.3


@async_test
async def test_a_deadline_summed_in_floats_is_reached_by_the_same_time_in_whole_units() -> None:
    clock = ManualClock()
    time = clock.time()
    due = Moment(0.1 + 0.2)
    sleeping = asyncio.ensure_future(time.sleep_until(waits.SESSION_HEARTBEAT, due))
    await clock.settled(waits.SESSION_HEARTBEAT.name, 1)

    await clock.advance(0.3)

    await bounded("the sleeper", sleeping)
