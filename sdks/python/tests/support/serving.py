"""A responder run against a scripted node, with the clock and the tokens a test moves."""

from __future__ import annotations

import asyncio
import contextlib
from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel.responder.handled import Response
from ostrel.responder.handlers import Handler, Handlers
from ostrel.responder.serve import Serve
from support import session_frames as s
from support.aio import bounded
from support.handlers_kit import CREATE, DESCRIPTOR, HASH
from support.session_node import SessionNode

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from ostrel.gateway.v1 import gateway_pb2 as pb
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.handled import Handled
    from support.peer import PeerConnection
    from support.wired import Wired

REG_REF = "registration"


@dataclass
class Run:
    """A responder that runs until the test stops it."""

    wired: Wired
    serve: Serve
    task: asyncio.Task[None]
    stop: asyncio.Event

    def shut_down(self) -> None:
        self.stop.set()

    async def outcome(self) -> BaseException | None:
        """How the responder ended: the error that ended it, or none for an orderly end."""
        try:
            await bounded("the responder to end", self.task)
        except Exception as error:
            return error
        return None

    async def abandon(self) -> None:
        """Ends a responder the test no longer needs, whatever it was doing."""
        self.task.cancel()
        with contextlib.suppress(asyncio.CancelledError, Exception):
            await self.task


def serving(handler: Handler | None = None, *, op: str = CREATE) -> Handlers:
    async def echo(_ctx: Ctx, payload: bytes) -> Handled:
        return Response(payload)

    return Handlers(
        content_hash=HASH,
        descriptor_set=DESCRIPTOR,
        entries=[handler or Handler.unary(op, echo)],
    )


def responder(wired: Wired, handlers: Handlers | None = None) -> Serve:
    """A responder of one registration, in the group `orders`, taking two invocations at once."""
    return Serve(wired.gateway, handlers or serving()).group("orders").capacity(2)


async def _stopped(stop: asyncio.Event) -> None:
    await stop.wait()


def run(wired: Wired, serve: Serve) -> Run:
    stop = asyncio.Event()
    task = asyncio.ensure_future(serve.run_until(_stopped(stop)))
    return Run(wired, serve, task, stop)


async def accepted(wired: Wired) -> SessionNode:
    return await SessionNode.accept(await bounded("a connection", wired.peer.connection()))


async def next_session(connection: PeerConnection) -> SessionNode:
    return await bounded("a session", SessionNode.accept(connection))


async def registered(
    wired: Wired, serve: Serve | None = None, *, capabilities: tuple[str, ...] | None = None
) -> tuple[Run, SessionNode]:
    """A responder whose first session is welcomed, registered and granted all its credits."""
    running = run(wired, serve or responder(wired))
    node = await accepted(wired)
    welcome = s.welcome() if capabilities is None else s.welcome(capabilities=capabilities)
    node.send(welcome)
    await node.next_of("register")
    node.send(s.registered())
    await node.next_of("grant")
    return running, node


def grant_of(frame: pb.SessionClientFrame) -> tuple[str, int]:
    return frame.grant.reg_id, frame.grant.n


async def until(what: str, condition: Callable[[], bool]) -> None:
    from support.aio import eventually  # noqa: PLC0415

    await eventually(what, condition)


async def settled(awaitable: Awaitable[None]) -> None:
    await bounded("a step of the responder", awaitable)
