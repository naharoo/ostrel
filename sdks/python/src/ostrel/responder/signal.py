"""A wake that is not lost: a notification made while nobody waits is kept for the next wait."""

from __future__ import annotations

import asyncio


class Signal:
    """One waiter at a time is woken by `notify`; a `notify` made before the wait ends the wait."""

    def __init__(self) -> None:
        self._notified = False
        self._waiter: asyncio.Future[None] | None = None

    def notify(self) -> None:
        self._notified = True
        if self._waiter is not None and not self._waiter.done():
            self._waiter.set_result(None)

    def is_notified(self) -> bool:
        """Whether a notification is kept for the next wait."""
        return self._notified

    async def wait(self) -> None:
        """Returns once notified, which it consumes."""
        while not self._notified:
            self._waiter = asyncio.get_running_loop().create_future()
            try:
                await self._waiter
            finally:
                self._waiter = None
        self._notified = False
