from __future__ import annotations

import asyncio

from ostrel.responder.signal import Signal
from support.aio import async_test, bounded


@async_test
async def test_a_notification_made_before_the_wait_ends_it_and_is_consumed() -> None:
    signal = Signal()
    signal.notify()
    await bounded("a notified signal", signal.wait())
    waiting = asyncio.ensure_future(signal.wait())
    signal.notify()
    await bounded("a second notification", waiting)


@async_test
async def test_a_wait_that_began_first_is_ended_by_the_notification() -> None:
    signal = Signal()
    waiting = asyncio.ensure_future(signal.wait())
    signal.notify()
    signal.notify()
    await bounded("the wake", waiting)


def test_a_signal_says_whether_it_holds_a_notification_nobody_waited_for() -> None:
    signal = Signal()
    assert not signal.is_notified()
    signal.notify()
    assert signal.is_notified()
