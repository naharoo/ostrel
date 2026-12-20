"""What a generated stub declares of its ops and errors, and how a call's end becomes a result."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, ClassVar, Generic, Literal, TypeVar

from google.protobuf.message import DecodeError, Message

from ostrel.outcome import (
    CallFailed,
    Completion,
    Executed,
    Interruption,
    ReportedError,
    Response,
)

if TYPE_CHECKING:
    from collections.abc import Callable

Keying = Literal["request", "header", "generated"]

Req = TypeVar("Req", bound=Message)
Resp = TypeVar("Resp", bound=Message)
Payload = TypeVar("Payload", bound=Message)


class DeclaredError(Exception):
    """The base of the exceptions an op declares, which says what the responder said of one."""

    def __init__(
        self,
        *args: object,
        message: str = "",
        retryable: bool = False,
        executed: Executed = Executed.UNSPECIFIED,
    ) -> None:
        super().__init__(*args)
        self.message = message
        self.retryable = retryable
        self.executed = executed


Err = TypeVar("Err", bound=DeclaredError)


class Declared(DeclaredError, Generic[Payload]):  # noqa: N818
    """An error an op declares, carrying the message the contract gives it.

    A subclass names the protobuf type it carries in `type_name` and `message_type`; a handler
    raises it and a caller catches it.
    """

    type_name: ClassVar[str]
    message_type: ClassVar[type[Message]]

    def __init__(
        self,
        payload: Payload,
        *,
        message: str = "",
        retryable: bool = False,
        executed: Executed = Executed.UNSPECIFIED,
    ) -> None:
        super().__init__(payload, message=message, retryable=retryable, executed=executed)
        self.payload = payload

    def __str__(self) -> str:
        return self.message or self.type_name


@dataclass(frozen=True, kw_only=True)
class KeyField(Generic[Req]):
    """The field of a request an op takes its idempotency key from."""

    path: str
    is_empty: Callable[[Req], bool]


@dataclass(frozen=True, kw_only=True)
class Op(Generic[Req, Resp, Err]):
    """An op as its stub declares it."""

    id: str
    content_hash: str
    request_type_name: str
    request: type[Req]
    response: type[Resp]
    errors: tuple[type[Declared[Any]], ...]
    at_least_once: bool = False
    keying: Keying | None = None
    key_field: KeyField[Req] | None = None
    targets_group: bool = False
    deprecated: bool = False


class UnaryOp(Op[Req, Resp, Err]):
    """An op that answers one response to one request."""


class BroadcastOp(Op[Req, Resp, Err]):
    """An op whose call goes to every group and answers a result per branch."""


class RequestStreamOp(Op[Req, Resp, Err]):
    """An op that answers a stream of responses to one request."""


class StreamRequestOp(Op[Req, Resp, Err]):
    """An op that answers one response to a stream of requests."""


class ChannelOp(Op[Req, Resp, Err]):
    """An op whose request and response are both streams."""


def result_of(op: Op[Req, Resp, Err], completion: Completion) -> Resp:
    """The response `completion` carries, or the exception it ends the call with."""
    if isinstance(completion, CallFailed):
        raise completion
    if isinstance(completion, Response):
        return _decoded(op.response, completion.payload, "the response", Executed.YES)
    raise error_of(op, completion)


def _decoded(kind: type[Resp], payload: bytes, what: str, executed: Executed) -> Resp:
    try:
        return kind.FromString(payload)
    except DecodeError as error:
        reason = f"{what} does not decode: {error}"
        raise CallFailed.interrupted(Interruption.unreadable_response(reason, executed)) from error


def error_of(op: Op[Req, Resp, Err], reported: ReportedError) -> Exception:
    """The exception a responder's error is for a caller of `op`: the error the op declares, or
    an undeclared one."""
    for declared in op.errors:
        if declared.type_name == reported.type_name:
            payload = _decoded(
                declared.message_type,
                reported.payload,
                f"the error `{reported.type_name}`",
                reported.executed,
            )
            return declared(
                payload,
                message=reported.message,
                retryable=reported.retryable,
                executed=reported.executed,
            )
    failure = Interruption.undeclared_error(reported.type_name, reported.executed)
    return CallFailed.interrupted(failure)
