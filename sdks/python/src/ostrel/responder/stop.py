"""Why an attempt is being stopped, and the wait a handler makes for it."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from ostrel.responder.cancelled import Cancelled


class Stop:
    """The reason an attempt is stopped for: the first one set is the one kept."""

    def __init__(self) -> None:
        self.reason: Cancelled | None = None
        self._stopped = asyncio.Event()

    def set(self, why: Cancelled) -> bool:
        """Records `why` unless the attempt was stopped already; says whether it was recorded."""
        if self.reason is not None:
            return False
        self.reason = why
        self._stopped.set()
        return True

    async def wait(self) -> Cancelled:
        """Returns why the attempt is stopped, once it is."""
        await self._stopped.wait()
        assert self.reason is not None  # noqa: S101
        return self.reason
