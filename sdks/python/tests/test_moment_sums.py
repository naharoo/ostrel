from __future__ import annotations

import asyncio
import math

import pytest

from ostrel import waits
from ostrel.responder.attempts import resend_backoff
from ostrel.timing import HORIZON, Elapsed, Moment, Time
from support.aio import async_test, bounded
from support.manual_time import ManualTime


def test_durations_added_to_a_moment_sum_exactly() -> None:
    assert Moment(0) + 0.1 + 0.2 == Moment(0) + 0.3


@async_test
async def test_a_silence_of_three_intervals_of_a_tenth_ends_at_three_tenths() -> None:
    clock = ManualTime()
    time = Time(clock)
    waiting = asyncio.ensure_future(
        time.timeout(waits.KEEPALIVE_SILENCE, 0.1 * 3, asyncio.Event().wait())
    )
    await clock.until_asleep(waits.KEEPALIVE_SILENCE)

    clock.advance(0.3)

    with pytest.raises(Elapsed):
        await bounded("the silence", waiting)


@async_test
async def test_a_result_backed_off_from_a_tenth_is_due_when_the_clock_has_counted_that_long() -> (
    None
):
    clock = ManualTime()
    time = Time(clock)
    clock.advance(0.1)
    due = time.now() + resend_backoff(1, 10.0)
    sleeping = asyncio.ensure_future(time.sleep_until(waits.SESSION_RESULT_RETRY, due))
    await clock.until_asleep(waits.SESSION_RESULT_RETRY)

    clock.advance(0.15)
    clock.advance(0.05)

    await bounded("the retry", sleeping)


def test_a_span_is_rounded_to_the_nearest_nanosecond_not_cut() -> None:
    assert Moment(0) + 1.001 == Moment(1_001_000_000)


def test_a_negative_span_adds_nothing() -> None:
    assert Moment(5) + -1.0 == Moment(5)


def test_a_span_without_end_is_the_horizon() -> None:
    assert Moment(0) + math.inf == Moment(HORIZON)


def test_a_moment_never_passes_the_horizon() -> None:
    assert Moment(1) + 1e30 == Moment(HORIZON)
    assert Moment(HORIZON) + 1.0 == Moment(HORIZON)


def test_the_runtime_source_counts_from_its_own_start() -> None:
    assert Time.runtime().now() - Moment(0) < 1.0


def test_the_seconds_between_two_moments_are_signed() -> None:
    later = Moment(0) + 2.5
    assert (later - Moment(0), Moment(0) - later) == (2.5, -2.5)
