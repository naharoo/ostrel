"""ADR 1041 says a responder fixture of the matrix drains and exits on `SIGTERM`. The drain is the
SDK's, and `test_public_surface.py` covers it; what these tests pin is the half nothing else in the
repository reaches — that a signal becomes the shutdown the responder is run until, on the
asynchronous surface the fixtures and real deployments use. No matrix cell can reach it: a cell
drops its responder process, which kills it, and no cell sends `SIGTERM`; the only other
signal-to-shutdown test is `ostrel.sync`'s `SIGINT`.
"""

from __future__ import annotations

import asyncio
import contextlib
import signal
from typing import TYPE_CHECKING, Any, TypeVar

from matrix.signals import stop_on_sigterm
from support import session_frames as s
from support.aio import async_test, bounded
from support.peer import ScriptedPeer
from support.serving import accepted, responder
from support.wired import Wired

if TYPE_CHECKING:
    from collections.abc import Awaitable, Iterator

    from support.session_node import SessionNode

T = TypeVar("T")


class Signals:
    """What took the signals raised inside the block, and what the loop reported about them."""

    def __init__(self) -> None:
        self.fallback: list[int] = []
        """The signals the fallback took, which is every one the responder's own handler did not."""
        self.fell_back: asyncio.Future[int] = asyncio.get_running_loop().create_future()
        """Completed by the first signal the fallback takes, so that a test can wait on the wiring
        being absent as a condition rather than wait out a bound and report nothing."""
        self.reported: list[dict[str, Any]] = []
        """What the loop's exception handler was given, which is where a signal callback's failure
        lands: it never reaches the awaiting test."""

    def take(self, number: int) -> None:
        self.fallback.append(number)
        if not self.fell_back.done():
            self.fell_back.set_result(number)


async def which_came_first(what: str, wanted: Awaitable[T], unwired: asyncio.Future[int]) -> T:
    """`wanted`, unless the fallback took the signal first, which says the wiring is missing.

    Both outcomes are conditions, so neither is read by waiting out a bound: a test whose signal
    nothing handled fails as soon as the fallback takes it, naming that, rather than as a timeout
    naming only the test.
    """
    expected = asyncio.ensure_future(wanted)
    either: set[asyncio.Future[Any]] = {expected, unwired}
    done, _pending = await bounded(what, asyncio.wait(either, return_when=asyncio.FIRST_COMPLETED))
    if unwired in done:
        expected.cancel()
        message = f"the fallback took the signal, so nothing wired it to the loop; wanted {what}"
        raise AssertionError(message)
    return await expected


@contextlib.contextmanager
def signals_of_this_process() -> Iterator[Signals]:
    """Leaves `SIGTERM` as it was found, with a fallback under the handler the test expects.

    The disposition is process-wide, so a test that installed one and left it would decide what
    another test does with a signal. The fallback is what makes this test safe to fail: the default
    disposition of `SIGTERM` is to kill the process, so a responder that never wired the signal
    would end the whole run at that line rather than fail one test.
    """
    loop = asyncio.get_running_loop()
    held = signal.getsignal(signal.SIGTERM)
    signals = Signals()
    signal.signal(
        signal.SIGTERM, lambda number, _frame: loop.call_soon_threadsafe(signals.take, number)
    )
    loop.set_exception_handler(lambda _loop, context: signals.reported.append(context))
    try:
        yield signals
    finally:
        loop.set_exception_handler(None)
        with contextlib.suppress(NotImplementedError, RuntimeError):
            loop.remove_signal_handler(signal.SIGTERM)
        signal.signal(signal.SIGTERM, held)


async def welcomed_and_registered(wired: Wired) -> SessionNode:
    """A node that has welcomed the responder, held its registration and granted its credits."""
    node = await accepted(wired)
    node.send(s.welcome())
    await bounded("the register", node.next_of("register"))
    node.send(s.registered())
    await bounded("the grant", node.next_of("grant"))
    return node


@async_test
async def test_a_sigterm_becomes_the_shutdown_a_responder_fixture_is_run_until() -> None:
    with signals_of_this_process() as signals:
        async with ScriptedPeer.listen() as peer:
            wired = Wired(peer)
            serve = responder(wired)
            stopping = stop_on_sigterm(asyncio.get_running_loop())
            running = asyncio.ensure_future(serve.run_until(stopping))
            node = await welcomed_and_registered(wired)

            signal.raise_signal(signal.SIGTERM)

            await which_came_first(
                "the drain the signal asks for", node.next_of("drain"), signals.fell_back
            )
            node.send(s.drained())
            node.end()
            await bounded("the responder to end", running)

        assert signals.fallback == [], "the fallback took a signal the responder should have"


@async_test
async def test_a_second_sigterm_while_the_responder_drains_asks_for_nothing_more() -> None:
    with signals_of_this_process() as signals:
        async with ScriptedPeer.listen() as peer:
            wired = Wired(peer)
            serve = responder(wired)
            stopping = stop_on_sigterm(asyncio.get_running_loop())
            running = asyncio.ensure_future(serve.run_until(stopping))
            node = await welcomed_and_registered(wired)

            signal.raise_signal(signal.SIGTERM)
            await which_came_first(
                "the drain the signal asks for", node.next_of("drain"), signals.fell_back
            )
            signal.raise_signal(signal.SIGTERM)

            node.send(s.drained())
            node.end()
            await bounded("the responder to end", running)

    # Both signals were taken by the responder's handler, and the second one's callback ran before
    # the drain was answered — so the absence below is read only after the opposite had its chance.
    # A handler that completed its stop twice reports an InvalidStateError here, while the responder
    # would still have drained once and every other assertion would pass.
    assert signals.fallback == [], "the fallback took a signal the responder should have"
    assert signals.reported == [], f"the second signal was not ignored: {signals.reported}"
