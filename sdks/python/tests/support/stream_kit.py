"""The ends of a streaming attempt a test holds: what the handler reads and writes, and what the
runtime does to the port."""

from __future__ import annotations

from dataclasses import dataclass, replace
from typing import TYPE_CHECKING

from ostrel.responder.stream import IncomingError, ItemSendError, Port, RawIncoming, RawSender

from ostrel.responder.handled import CancelReported, Response
from ostrel.responder.handlers import Handler
from ostrel.responder.pattern import UNLIMITED_ITEM_BYTES, StreamKind, StreamStart
from ostrel.responder.signal import Signal
from ostrel.responder.stop import Stop
from support.attempt_kit import STREAM_OP, invoked

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from ostrel.responder.cancelled import Cancelled
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.frames import Invoked
    from ostrel.responder.handled import Handled


@dataclass
class Ends:
    port: Port
    stop: Stop
    wake: Signal

    def incoming(self) -> RawIncoming:
        return RawIncoming(self.port)

    def sender(self) -> RawSender:
        return RawSender(self.port)

    def stop_with(self, why: Cancelled) -> None:
        self.stop.set(why)


def opened(  # noqa: PLR0913
    kind: StreamKind,
    first_item: bytes | None = None,
    granted_items: int = 0,
    granted_bytes: int = 0,
    *,
    max_item_bytes: int = UNLIMITED_ITEM_BYTES,
    max_items: int | None = None,
) -> Ends:
    stop, wake = Stop(), Signal()
    start = StreamStart(
        kind=kind,
        first_item_carried=first_item is not None,
        credits=granted_items,
        credit_bytes=granted_bytes,
        max_item_bytes=max_item_bytes,
        max_items=max_items,
    )
    return Ends(Port(start, first_item, stop, wake), stop, wake)


def stream_invoked(  # noqa: PLR0913
    call: str,
    kind: StreamKind,
    payload: bytes | None,
    granted_items: int,
    granted_bytes: int,
    *,
    op: str = STREAM_OP,
    number: int = 1,
) -> Invoked:
    """The invocation of a streaming op, which grants `down` the items and bytes given."""
    plain = invoked(call=call, number=number, op=op, payload=payload or b"")
    start = StreamStart(
        kind=kind,
        first_item_carried=kind is not StreamKind.REQUEST_STREAM and payload is not None,
        credits=granted_items,
        credit_bytes=granted_bytes,
        max_item_bytes=UNLIMITED_ITEM_BYTES,
        max_items=None,
    )
    return replace(plain, stream=start)


def channel_of(
    run: Callable[[Ctx, RawIncoming, RawSender], Awaitable[Handled]], op: str = STREAM_OP
) -> Handler:
    async def serve(ctx: Ctx, _request: bytes, items: RawIncoming, out: RawSender) -> Handled:
        return await run(ctx, items, out)

    return Handler.channel(op, serve)


def request_streaming(
    run: Callable[[Ctx, bytes, RawSender], Awaitable[Handled]], op: str = STREAM_OP
) -> Handler:
    async def serve(ctx: Ctx, request: bytes, _items: RawIncoming, out: RawSender) -> Handled:
        return await run(ctx, request, out)

    return Handler.request_stream(op, serve)


def stream_requesting(
    run: Callable[[Ctx, RawIncoming], Awaitable[Handled]], op: str = STREAM_OP
) -> Handler:
    async def serve(ctx: Ctx, _request: bytes, items: RawIncoming, _out: RawSender) -> Handled:
        return await run(ctx, items)

    return Handler.stream_request(op, serve)


async def shouted(_ctx: Ctx, items: RawIncoming, out: RawSender) -> Handled:
    """Answers every item it reads with the same bytes in upper case, and ends with an empty
    response once the caller half-closed."""
    while True:
        try:
            read = await items.next()
        except IncomingError as error:
            return Response(str(error).encode())
        if read is None:
            return Response(b"")
        try:
            await out.send(read.upper())
        except ItemSendError:
            return CancelReported()


def shouting(op: str = STREAM_OP) -> Handler:
    return channel_of(shouted, op)
