"""What a responder tells the node about how an attempt ended.

The details a responder sends are fixed text of this runtime, never what a handler said: a stack
trace or a database error must not reach a caller, so what went wrong is logged where the responder
runs and the node is told only which kind of failure it was.
"""

from __future__ import annotations

import enum
from typing import TYPE_CHECKING

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder.handled import (
    CancelReported,
    DeclaredReply,
    Handled,
    Response,
    Undeclared,
)

if TYPE_CHECKING:
    from ostrel.responder.ids import AttemptRef

UNDECLARED_ERROR = "UNDECLARED_ERROR"
DRAIN_TIMEOUT = "DRAIN_TIMEOUT"


class Failed(enum.Enum):
    """Why an attempt ended `RESPONDER_FAILED`."""

    PANICKED = ("the handler panicked", "")
    UNDECLARED = (
        "the handler failed with an error the op does not declare",
        UNDECLARED_ERROR,
    )
    DRAIN_TIMEOUT = ("the responder stopped before the handler finished", DRAIN_TIMEOUT)
    NO_HANDLER = ("the responder serves no handler for the op", "")
    UNREADABLE_INVOCATION = ("the responder cannot read the invocation", "")
    UNKNOWN_REGISTRATION = ("the responder holds no registration of the invocation", "")
    WRONG_PATTERN = (
        "the handler of the op serves another exchange pattern than the invocation",
        "",
    )

    @property
    def detail(self) -> str:
        return self.value[0]

    @property
    def detail_code(self) -> str:
        return self.value[1]


Reported = Response | DeclaredReply | CancelReported | Failed


def reported_of(handled: Handled) -> Reported:
    """How an attempt whose handler ended as `handled` is reported."""
    if isinstance(handled, Undeclared):
        return Failed.UNDECLARED
    return handled


def to_wire(reported: Reported, attempt: AttemptRef) -> pb.Result:
    """The result frame body that reports `attempt` ended as `reported`."""
    ref = pb.AttemptRef(call_id=attempt.call_id, branch=attempt.branch, attempt=attempt.attempt)
    if isinstance(reported, Response):
        return pb.Result(ref=ref, payload=reported.payload)
    if isinstance(reported, DeclaredReply):
        error = pb.AppError(
            type=reported.type_name,
            payload=reported.payload,
            retryable=reported.retryable,
            message=reported.message,
        )
        return pb.Result(ref=ref, app_error=error)
    if isinstance(reported, CancelReported):
        return pb.Result(ref=ref, cancelled=pb.CancelAck())
    failure = pb.Failure(detail=reported.detail, detail_code=reported.detail_code)
    return pb.Result(ref=ref, failure=failure)
