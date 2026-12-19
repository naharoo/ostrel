"""The handlers a generated stub builds from the methods its service's author implemented."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any, TypeVar

from google.protobuf.message import DecodeError, Message

from ostrel.ops import Declared
from ostrel.responder.handled import CancelReported, DeclaredReply, Response, Undeclared
from ostrel.responder.handler_error import HandlerCancelled, UndeclaredError
from ostrel.responder.handlers import Handler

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
