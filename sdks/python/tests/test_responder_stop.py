from __future__ import annotations

import asyncio

from ostrel.responder.stop import Stop

from ostrel.responder.cancelled import DeadlinePassed, Gone, Requested
from support.aio import async_test, bounded


def test_a_stop_holds_no_reason_until_it_is_set() -> None:
    assert Stop().reason is None


def test_the_first_reason_is_the_one_kept_and_setting_says_whether_it_took() -> None:
    stop = Stop()
    assert stop.set(Requested("by the caller")) is True
    assert stop.set(Gone()) is False
    assert stop.reason == Requested("by the caller")


@async_test
async def test_waiting_for_a_stop_that_is_set_returns_its_reason_at_once() -> None:
    stop = Stop()
    stop.set(DeadlinePassed())
    assert await bounded("a stop that is set", stop.wait()) == DeadlinePassed()


@async_test
async def test_waiting_for_a_stop_returns_once_it_is_set_and_every_waiter_hears_it() -> None:
    stop = Stop()
    waiters = [asyncio.ensure_future(stop.wait()) for _ in range(2)]
    stop.set(Gone())
    assert [await bounded("the stop", waiter) for waiter in waiters] == [Gone(), Gone()]
