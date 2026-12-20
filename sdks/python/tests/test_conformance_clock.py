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


@async_test
async def test_a_timer_armed_and_never_polled_does_not_answer_the_asleep_clause() -> None:
    """`asleep`'s second clause — enough begun since the last advance and none asleep — must not be
    answered by a timer that is not asleep yet, or the `advance` that follows misses it.

    The count that clause reads is therefore the one taken at the first poll, not at the arming. The
    negative below is read only after the opposite had its chance: `begun`, which reads the count
    taken at the arming, answers first, so the arming has certainly happened by then.
    """
    clock = ManualClock()
    name = waits.SESSION_HEARTBEAT.name

    clock.sleep_until(waits.SESSION_HEARTBEAT, clock.now() + 10.0)
    await bounded("the arming to be counted", clock.begun(name, 1))

    settling = asyncio.ensure_future(clock.settled(name, 1))
    registering = asyncio.ensure_future(
        eventually("the ask to be waiting", lambda: clock.watching() > 0)
    )
    done, pending = await bounded(
        "the clause either to answer or to wait",
        asyncio.wait({settling, registering}, return_when=asyncio.FIRST_COMPLETED),
    )
    for task in pending:
        task.cancel()

    assert settling not in done, "the asleep clause was answered by a timer that is not asleep"
    settling.cancel()


@async_test
async def test_the_arming_and_the_sleeping_of_an_sdk_timer_cannot_be_told_apart() -> None:
    """Through the seam the SDK uses, nothing can observe a timer counted as begun but not yet
    asleep: `_Timer` registers before its first suspension, so the two happen in one step.

    This is what keeps the arming count safe to take at the arming, and it is not obvious from
    either end — an `await` added before the registration would reopen it silently.
    """
    clock = ManualClock()
    time = clock.time()
    name = waits.SESSION_HEARTBEAT.name
    sleeping = asyncio.ensure_future(time.sleep_until(waits.SESSION_HEARTBEAT, time.now() + 10.0))

    await bounded("the timer to settle", clock.settled(name, 1))
    asleep_when_settled = clock.asleep(name)

    await bounded("the advance", clock.advance(10_000))
    await bounded("the sleeper", sleeping)

    assert asleep_when_settled == 1, (
        f"settled answered with {asleep_when_settled} asleep, so an advance could miss the timer"
    )


@async_test
async def test_a_timer_the_loop_never_stepped_is_still_counted_as_begun() -> None:
    """`arm_timers` schedules a timer and the loop steps it later, or never: a select that returns
    on another future first leaves it cancelled, unstepped.

    `began` counts a timer the SDK decided to arm, so it must count that one. It can only do so if
    the arming reaches the clock when the SDK asks for it, rather than when the loop gets round to
    the task — which is why `Time.sleep_until` hands back the source's wait instead of being a
    coroutine that holds it.
    """
    clock = ManualClock()
    time = clock.time()
    name = waits.SESSION_HEARTBEAT.name

    armed = asyncio.ensure_future(time.sleep_until(waits.SESSION_HEARTBEAT, time.now() + 10.0))

    assert clock.began(name) == 1, "a timer the loop has not stepped was counted nowhere"
    armed.cancel()
    await asyncio.gather(armed, return_exceptions=True)


@async_test
async def test_a_timer_of_a_span_the_loop_never_stepped_is_counted_as_begun() -> None:
    """The same of `sleep`, which is what the handler deadline and the backoffs arm."""
    clock = ManualClock()
    time = clock.time()
    name = waits.HANDLER_DEADLINE.name

    armed = asyncio.ensure_future(time.sleep(waits.HANDLER_DEADLINE, 10.0))

    assert clock.began(name) == 1, "a timer of a span the loop has not stepped was counted nowhere"
    armed.cancel()
    await asyncio.gather(armed, return_exceptions=True)


@async_test
async def test_a_wait_is_asked_for_even_where_the_answer_needs_no_waiting() -> None:
    """`timeout` asks its source for the wait whether or not the answer is already there.

    A read answered within one step of the loop is the ordinary case on a busy stream, and a port
    that asks for no wait there counts fewer waits than one that asks: the count names the timer a
    scenario then moves the clock by, so two ports reading the same frames must ask the same number
    of times. The answer still wins the race, which is what the eager read is for.
    """
    clock = ManualClock()
    time = clock.time()
    name = waits.KEEPALIVE_SILENCE.name

    answered: asyncio.Future[str] = asyncio.get_running_loop().create_future()
    answered.set_result("here already")

    assert await bounded("the answer", time.timeout(waits.KEEPALIVE_SILENCE, 10.0, answered)) == (
        "here already"
    )
    assert clock.began(name) == 1, "a wait the SDK needed no answer from was never asked for"


@async_test
async def test_an_answer_that_lands_with_the_wait_is_still_the_answer() -> None:
    """A wait of no time at all ends in the step it is asked for, so it ends beside an answer that
    needs one step: the answer wins, because it is read after the race and not before it.

    This is the guarantee the eager read is credited with, pinned where it actually lives — the
    race's outcome is decided by whether the answer is there when the race ends, so the wait can be
    asked for unconditionally without the answer ever being lost to it.
    """
    clock = ManualClock()
    time = clock.time()

    async def answers_after_one_step() -> str:
        await asyncio.sleep(0)
        return "the answer"

    answer = await bounded(
        "the answer",
        time.timeout(waits.KEEPALIVE_SILENCE, 0.0, answers_after_one_step()),
    )

    assert answer == "the answer", "a wait that ended in the same step took the answer with it"
