"""Invocations a test hands the attempts of a responder, and handlers that wait for the test."""

from __future__ import annotations

import asyncio
from typing import TYPE_CHECKING

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder import frames
from ostrel.responder.handlers import Handler
from ostrel.responder.ids import AttemptRef
from support import session_frames as s

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from ostrel.responder.ctx import Ctx

    from ostrel.responder.handled import Handled

OP = "acme.orders.v1.Orders/Create"
STREAM_OP = "acme.orders.v1.Feed/Watch"
FIRST = AttemptRef(s.CALL, "", 1)
SECOND = AttemptRef(s.OTHER_CALL, "", 1)
THIRD = AttemptRef(s.THIRD_CALL, "", 1)


def invoked(  # noqa: PLR0913
    *,
    call: str = s.CALL,
    number: int = 1,
    branch: str = "",
    op: str = OP,
    payload: bytes = b"request",
    time_left: float | None = None,
    pattern: int = pb.REQUEST_RESPONSE,
    trace: pb.TraceContext | None = None,
) -> frames.Invoked:
    frame = s.invocation(op=op, call=call, number=number, branch=branch, payload=payload)
    frame.invocation.exchange_pattern = pattern  # type: ignore[assignment]
    if time_left is not None:
        s.set_duration(frame.invocation.time_left, time_left)
    if trace is not None:
        frame.invocation.trace.CopyFrom(trace)
    served = frames.served_of(frame)
    assert isinstance(served, frames.Invoked)
    return served


class Gate:
    """A handler that says it started, and answers once the test lets it."""

    def __init__(self, answer: Handled | None = None) -> None:
        from ostrel.responder.handled import Response  # noqa: PLC0415

        self.started = asyncio.Event()
        self.open = asyncio.Event()
        self.returned = asyncio.Event()
        self.ctx: Ctx | None = None
        self.payloads: list[bytes] = []
        self._answer: Handled = answer if answer is not None else Response(b"answer")

    async def run(self, ctx: Ctx, payload: bytes) -> Handled:
        self.ctx = ctx
        self.payloads.append(payload)
        self.started.set()
        await self.open.wait()
        self.returned.set()
        return self._answer

    def handler(self, op: str = OP) -> Handler:
        return Handler.unary(op, self.run)


def returning(answer: Handled, op: str = OP) -> Handler:
    async def run(_ctx: Ctx, _payload: bytes) -> Handled:
        return answer

    return Handler.unary(op, run)


def raising(error: Exception, op: str = OP) -> Handler:
    async def run(_ctx: Ctx, _payload: bytes) -> Handled:
        raise error

    return Handler.unary(op, run)


def handler_of(run: Callable[[Ctx, bytes], Awaitable[Handled]], op: str = OP) -> Handler:
    return Handler.unary(op, run)
