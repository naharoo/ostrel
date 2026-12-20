"""What a responder tells the program that waits for it: the node accepted every registration, or
why it never will."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from ostrel.responder.serve_error import ServeError


class _Answer:
    def __init__(self) -> None:
        self.error: ServeError | None = None
        self.given = False
        self.event = asyncio.Event()


class ReadySender:
    """The end of `Ready` the responder answers: once."""

    def __init__(self, answer: _Answer) -> None:
        self._answer = answer

    def send(self, error: ServeError | None) -> None:
        """Answers that the responder is ready, or why it never will be. A second answer changes
        nothing."""
        if self._answer.given:
            return
        self._answer.given = True
        self._answer.error = error
        self._answer.event.set()


class Ready:
    """Completes when the node holds every registration of a responder, and fails with the reason
    the responder ended when it ended first. It completes once: a Session that is lost later does
    not undo it."""

    def __init__(self) -> None:
        self._answer = _Answer()

    def sender(self) -> ReadySender:
        return ReadySender(self._answer)

    async def wait(self) -> None:
        """Waits for the responder, which must be run meanwhile, to be registered.

        Raises the error that ended the responder before it was registered, among them the node's
        refusal of a registration, or a `ServeError` of the fault `STOPPED_BEFORE_READY` when it
        stopped without one or was dropped without being run.
        """
        await self._answer.event.wait()
        if self._answer.error is not None:
            raise self._answer.error
