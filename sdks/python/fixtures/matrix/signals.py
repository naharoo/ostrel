"""The stop a responder fixture of the matrix waits for, which is the first `SIGTERM` it is sent."""

from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import asyncio


def stop_on_sigterm(loop: asyncio.AbstractEventLoop) -> asyncio.Future[None]:
    """A future the first `SIGTERM` of `loop` completes, and a later one leaves alone.

    A second signal while the responder drains asks for nothing more: the drain has its own timeout,
    and completing a stop twice is an error the loop reports from a place no caller is awaiting.
    """
    return loop.create_future()
