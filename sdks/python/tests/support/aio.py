"""Runs a coroutine as a test, bounded, so that a test that waits for something that never comes fails and says so."""

from __future__ import annotations

import asyncio
import functools
from typing import TYPE_CHECKING, ParamSpec, TypeVar

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

P = ParamSpec("P")
T = TypeVar("T")

GRACE = 30.0
"""How long a test waits for a condition before it fails; never a quantity the code under test sees."""


async def bounded(what: str, awaitable: Awaitable[T]) -> T:
    """Awaits `awaitable`, failing the test with `what` when the condition never comes."""
    try:
        return await asyncio.wait_for(awaitable, GRACE)
    except TimeoutError:
        message = f"gave up waiting for {what}"
        raise AssertionError(message) from None


def async_test(test: Callable[P, Awaitable[None]]) -> Callable[P, None]:
    """Makes the coroutine function `test` a test that runs on an event loop of its own."""

    @functools.wraps(test)
    def run(*args: P.args, **kwargs: P.kwargs) -> None:
        async def scenario() -> None:
            await bounded(f"the end of `{test.__name__}`", test(*args, **kwargs))

        asyncio.run(scenario())

    return run
