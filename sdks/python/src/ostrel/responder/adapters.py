"""The handlers a generated stub builds from the methods its service's author implemented."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any, TypeVar

from google.protobuf.message import DecodeError, Message

from ostrel.ops import Declared
from ostrel.responder.handled import CancelReported, DeclaredReply, Response, Undeclared
from ostrel.responder.handler_error import HandlerCancelled, UndeclaredError
from ostrel.responder.handlers import Handler
from ostrel.responder.stream import (
    Incoming,
    IncomingError,
    IncomingFault,
    RawIncoming,
    RawSender,
    Sender,
)

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from ostrel.ops import Op
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.handled import Handled

Req = TypeVar("Req", bound=Message)
Resp = TypeVar("Resp", bound=Message)


def ended_with(op: Op[Any, Any, Any], error: Exception) -> Handled | None:
    """How a handler that raised `error` ended, or none for an exception that is a panic."""
    if isinstance(error, HandlerCancelled):
        return CancelReported()
    if isinstance(error, UndeclaredError):
        return Undeclared(error.description())
    if isinstance(error, Declared):
        if not isinstance(error, op.errors):
            return Undeclared(f"the op does not declare the error `{error.type_name}`")
        return DeclaredReply(
            type_name=error.type_name,
            payload=error.payload.SerializeToString(),
            retryable=error.retryable,
            message=error.message,
        )
    return None


def unary_handler(op: Op[Req, Resp, Any], method: Callable[[Ctx, Req], Awaitable[Resp]]) -> Handler:
    """The handler of a unary op, which answers each request `method` is given."""

    async def run(ctx: Ctx, payload: bytes) -> Handled:
        try:
            request = op.request.FromString(payload)
        except DecodeError as error:
            return Undeclared(f"the request does not decode: {error}")
        try:
            response = await method(ctx, request)
        except Exception as error:
            ended = ended_with(op, error)
            if ended is None:
                raise
            return ended
        return Response(response.SerializeToString())

    return Handler.unary(op.id, run)


def _decoding_request(op: Op[Req, Resp, Any], payload: bytes) -> Req | Undeclared:
    try:
        return op.request.FromString(payload)
    except DecodeError as error:
        return Undeclared(f"the request does not decode: {error}")


async def _ended(op: Op[Any, Any, Any], serve: Callable[[], Awaitable[Handled]]) -> Handled:
    try:
        return await serve()
    except IncomingError as error:
        if error.fault is not IncomingFault.UNDECODABLE:
            raise
        return Undeclared(str(error))
    except Exception as error:
        ended = ended_with(op, error)
        if ended is None:
            raise
        return ended


def request_stream_handler(
    op: Op[Req, Resp, Any],
    method: Callable[[Ctx, Req, Sender[Resp]], Awaitable[None]],
) -> Handler:
    """The handler of a request-stream op: it is given the request and the sender of its items."""

    async def run(ctx: Ctx, payload: bytes, _items: RawIncoming, out: RawSender) -> Handled:
        request = _decoding_request(op, payload)
        if isinstance(request, Undeclared):
            return request

        async def serve() -> Handled:
            await method(ctx, request, Sender(out, _serialized))
            return Response(b"")

        return await _ended(op, serve)

    return Handler.request_stream(op.id, run)


def stream_request_handler(
    op: Op[Req, Resp, Any],
    method: Callable[[Ctx, Incoming[Req]], Awaitable[Resp]],
) -> Handler:
    """The handler of a stream-request op: it is given its caller's items and answers one
    response."""

    async def run(ctx: Ctx, _payload: bytes, items: RawIncoming, _out: RawSender) -> Handled:
        async def serve() -> Handled:
            response = await method(ctx, Incoming(items, op.request.FromString))
            return Response(response.SerializeToString())

        return await _ended(op, serve)

    return Handler.stream_request(op.id, run)


def channel_handler(
    op: Op[Req, Resp, Any],
    method: Callable[[Ctx, Incoming[Req], Sender[Resp]], Awaitable[None]],
) -> Handler:
    """The handler of a channel op: it is given its caller's items and the sender of its own."""

    async def run(ctx: Ctx, _payload: bytes, items: RawIncoming, out: RawSender) -> Handled:
        async def serve() -> Handled:
            await method(ctx, Incoming(items, op.request.FromString), Sender(out, _serialized))
            return Response(b"")

        return await _ended(op, serve)

    return Handler.channel(op.id, run)


def _serialized(message: Message) -> bytes:
    return message.SerializeToString()
