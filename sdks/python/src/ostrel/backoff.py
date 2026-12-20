"""The wait between two submissions of a call: a draw over a window doubling with each failure."""

from __future__ import annotations

import random
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable

FIRST_WINDOW = 0.1
"""The window after the first failure, in seconds."""

MAX_WINDOW = 10.0
"""The window no failure widens past, in seconds."""

_LAST_DOUBLING = 7


class ReconnectBackoff:
    """Full jitter: the wait after a failure is drawn anywhere in a window that doubles."""

    def __init__(self, draw: Callable[[float], float]) -> None:
        self._draw = draw

    @classmethod
    def uniform(cls) -> ReconnectBackoff:
        return cls(lambda window: random.uniform(0.0, window))  # noqa: S311

    def after(self, failures: int) -> float:
        """How long to wait after `failures` failures in a row, `failures` being at least one."""
        window = min(FIRST_WINDOW * 2 ** min(failures - 1, _LAST_DOUBLING), MAX_WINDOW)
        return min(self._draw(window), window)
