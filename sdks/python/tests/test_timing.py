"""The time seam: every timer of the runtime reads one handle that a test can replace."""

from __future__ import annotations

import asyncio

import pytest

from ostrel.timing import Elapsed, Moment, Time, Wait
from support.aio import async_test, bounded
from support.manual_time import WALL_START, ManualTime

KEEPALIVE = Wait("sdk-keepalive-silence")


@async_test
async def test_a_time_reads_the_moments_and_the_wall_of_its_source() -> None:
    source = ManualTime()
    time = Time(source)
    source.advance(7.0)
    assert time.now() == Moment(0) + 7.0
    assert time.wall() == WALL_START + 7.0


@async_test
async def test_a_wall_reading_given_replaces_the_one_of_the_source() -> None:
    time = Time(ManualTime(), wall=lambda: 42.0)
    assert time.wall() == 42.0


@async_test
async def test_a_sleep_is_a_wait_of_the_name_given_until_now_plus_what_was_asked() -> None:
    source = ManualTime()
    source.advance(2.0)
    time = Time(source)
    sleeping = asyncio.ensure_future(time.sleep(KEEPALIVE, 3.0))
    await source.until_asleep(KEEPALIVE)
    source.advance(2.9)
    assert source.asleep(KEEPALIVE) == 1
    source.advance(0.1)
    await bounded("the sleep to end", sleeping)


@async_test
async def test_a_sleep_of_no_time_still_asks_the_source() -> None:
    source = ManualTime()
    await bounded("the sleep to end", Time(source).sleep(KEEPALIVE, 0.0))
    assert source.ended(KEEPALIVE) == 1


@async_test
async def test_a_timeout_answers_what_came_first_and_asks_for_the_wait_regardless() -> None:
    """The wait is asked for even where the answer needs no waiting, and the answer still wins.

    This asserted `started == 0` while the handle asked for a wait only where the answer was
    missing. A wait is counted where it is asked for, so asking less made this port count fewer
    waits than the others for the same frames, and the property was retracted.
    """
    source = ManualTime()

    async def answer() -> str:
        return "answered"

    assert await bounded("the answer", Time(source).timeout(KEEPALIVE, 5.0, answer())) == "answered"
    assert source.started(KEEPALIVE) == 1
    assert source.asleep(KEEPALIVE) == 0, "the wait outlived the answer"


@async_test
async def test_a_timeout_that_elapses_cancels_what_it_bounded() -> None:
    source = ManualTime()
    time = Time(source)
    cancelled = asyncio.Event()
    held = asyncio.Event()

    async def never() -> None:
        try:
            await held.wait()
        except asyncio.CancelledError:
            cancelled.set()
            raise

    bounding = asyncio.ensure_future(time.timeout(KEEPALIVE, 5.0, never()))
    await source.until_asleep(KEEPALIVE)
    source.advance(5.0)
    with pytest.raises(Elapsed):
        await bounded("the timeout to elapse", bounding)
    assert cancelled.is_set()


@async_test
async def test_a_timeout_hands_on_the_error_of_what_it_bounded() -> None:
    source = ManualTime()
    release = asyncio.Event()

    async def fails() -> None:
        await release.wait()
        message = "no good"
        raise ValueError(message)

    bounding = asyncio.ensure_future(Time(source).timeout(KEEPALIVE, 5.0, fails()))
    await source.until_asleep(KEEPALIVE)
    release.set()
    with pytest.raises(ValueError, match="no good"):
        await bounded("the error", bounding)


@async_test
async def test_a_timeout_that_is_cancelled_cancels_both_of_its_parts() -> None:
    source = ManualTime()
    cancelled = asyncio.Event()
    held = asyncio.Event()

    async def never() -> None:
        try:
            await held.wait()
        except asyncio.CancelledError:
            cancelled.set()
            raise

    bounding = asyncio.ensure_future(Time(source).timeout(KEEPALIVE, 5.0, never()))
    await source.until_asleep(KEEPALIVE)
    bounding.cancel()
    with pytest.raises(asyncio.CancelledError):
        await bounding
    assert cancelled.is_set()
    assert source.asleep(KEEPALIVE) == 0


@async_test
async def test_ticks_fall_a_period_after_the_moment_they_were_due() -> None:
    source = ManualTime()
    interval = Time(source).interval_at(KEEPALIVE, (Moment(0) + 10.0), 5.0)
    first = asyncio.ensure_future(interval.tick())
    await source.until_asleep(KEEPALIVE)
    source.advance(10.00390625)
    await bounded("the first tick", first)
    second = asyncio.ensure_future(interval.tick())
    await source.until_asleep(KEEPALIVE)
    source.advance(4.98828125)
    assert source.asleep(KEEPALIVE) == 1
    source.advance(0.0078125)
    assert source.asleep(KEEPALIVE) == 0
    await bounded("the second tick", second)


@async_test
async def test_a_tick_woken_late_misses_its_moment_and_the_next_is_a_period_from_the_wake() -> None:
    source = ManualTime()
    interval = Time(source).interval_at(KEEPALIVE, (Moment(0) + 10.0), 5.0)
    first = asyncio.ensure_future(interval.tick())
    await source.until_asleep(KEEPALIVE)
    source.advance(10.5)
    await bounded("the first tick", first)
    second = asyncio.ensure_future(interval.tick())
    await source.until_asleep(KEEPALIVE)
    source.advance(4.99)
    assert source.asleep(KEEPALIVE) == 1
    source.advance(0.01)
    await bounded("the second tick", second)


@async_test
async def test_resetting_an_interval_makes_the_next_tick_a_period_from_now() -> None:
    source = ManualTime()
    interval = Time(source).interval_at(KEEPALIVE, (Moment(0) + 10.0), 5.0)
    source.advance(8.0)
    interval.reset()
    tick = asyncio.ensure_future(interval.tick())
    await source.until_asleep(KEEPALIVE)
    source.advance(4.99)
    assert source.asleep(KEEPALIVE) == 1
    source.advance(0.01)
    await bounded("the tick", tick)


@async_test
async def test_the_runtime_time_counts_moments_that_never_go_back_and_a_wall_of_the_epoch() -> None:
    time = Time.runtime()
    first = time.now()
    await bounded("a sleep of no time", time.sleep(KEEPALIVE, 0.0))
    assert time.now() >= first
    assert time.wall() > WALL_START - 1.0e9


@async_test
async def test_a_wall_given_later_leaves_the_moments_to_the_source() -> None:
    source = ManualTime()
    time = Time(source).with_wall(lambda: 5.0)
    source.advance(1.0)
    assert (time.wall(), time.now()) == (5.0, Moment(0) + 1.0)
    assert time.given_wall() is not None
    assert Time(source).given_wall() is None
