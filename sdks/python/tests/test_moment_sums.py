from __future__ import annotations

import asyncio

import pytest

from ostrel import waits
from ostrel.responder.attempts import resend_backoff
from ostrel.timing import Elapsed, Moment, Time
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
