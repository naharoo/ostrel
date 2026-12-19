"""How a call ends: the codes of the wire, the failures the SDK decides, and the final frame."""

from __future__ import annotations

import enum
from dataclasses import dataclass
from typing import TYPE_CHECKING, TypeVar

from ostrel.gateway.v1 import gateway_pb2 as pb

if TYPE_CHECKING:
    from ostrel.token import TokenError

INVALID_RESPONSE = "INVALID_RESPONSE"
UNDECLARED_ERROR = "UNDECLARED_ERROR"


class RpcCode(enum.Enum):
    """A gRPC status code, by its number on the wire."""

    OK = 0
    CANCELLED = 1
    UNKNOWN = 2
    INVALID_ARGUMENT = 3
    DEADLINE_EXCEEDED = 4
    NOT_FOUND = 5
    ALREADY_EXISTS = 6
    PERMISSION_DENIED = 7
    RESOURCE_EXHAUSTED = 8
    FAILED_PRECONDITION = 9
    ABORTED = 10
    OUT_OF_RANGE = 11
    UNIMPLEMENTED = 12
    INTERNAL = 13
    UNAVAILABLE = 14
    DATA_LOSS = 15
    UNAUTHENTICATED = 16

    @classmethod
    def from_wire(cls, value: int) -> RpcCode:
        try:
            return cls(value)
        except ValueError:
            return cls.UNKNOWN

    @property
    def is_transient(self) -> bool:
        """Whether the same request may succeed when it is made again."""
        return self in _TRANSIENT

    @property
    def debug_name(self) -> str:
        """The name in the words the Rust SDK writes it in, such as `DeadlineExceeded`."""
        return "".join(word.capitalize() for word in self.name.split("_"))


_TRANSIENT = frozenset(
    {
        RpcCode.CANCELLED,
        RpcCode.UNKNOWN,
        RpcCode.DEADLINE_EXCEEDED,
        RpcCode.RESOURCE_EXHAUSTED,
        RpcCode.ABORTED,
        RpcCode.INTERNAL,
        RpcCode.UNAVAILABLE,
    }
)


class OutcomeCode(enum.Enum):
    """How the gateway says a call ended."""

    OK = pb.OK
    APP_ERROR = pb.APP_ERROR
    REJECTED = pb.REJECTED
    THROTTLED = pb.THROTTLED
    OVERLOADED = pb.OVERLOADED
    NO_RESPONDERS = pb.NO_RESPONDERS
    UNAVAILABLE = pb.UNAVAILABLE
    RESPONDER_LOST = pb.RESPONDER_LOST
    RESPONDER_FAILED = pb.RESPONDER_FAILED
    DEADLINE_EXCEEDED = pb.DEADLINE_EXCEEDED
    CANCELLED = pb.CANCELLED
    STREAM_INTERRUPTED = pb.STREAM_INTERRUPTED
    INCOMPLETE = pb.INCOMPLETE
    IDEMPOTENCY_CONFLICT = pb.IDEMPOTENCY_CONFLICT
    RESULT_EXPIRED = pb.RESULT_EXPIRED
    INTERNAL = pb.INTERNAL

    @classmethod
    def of(cls, value: int) -> OutcomeCode | None:
        """The code with this number, or None for `unspecified` and a number no one defined."""
        return _by_value(cls, value)


class Executed(enum.Enum):
    """Whether the op's handler ran."""

    UNSPECIFIED = 0
    NO = pb.NO
    YES = pb.YES
    UNKNOWN = pb.UNKNOWN

    @classmethod
    def of(cls, value: int) -> Executed:
        return _by_value(cls, value) or cls.UNSPECIFIED


class RejectReason(enum.Enum):
    """Why a call was rejected."""

    UNSPECIFIED = 0
    UNAUTHENTICATED = pb.UNAUTHENTICATED
    PERMISSION_DENIED = pb.PERMISSION_DENIED
    INVALID_ARGUMENT = pb.INVALID_ARGUMENT
    NOT_FOUND = pb.NOT_FOUND
    PAYLOAD_TOO_LARGE = pb.PAYLOAD_TOO_LARGE
    UNSUPPORTED = pb.UNSUPPORTED
    POLICY_INVALID = pb.POLICY_INVALID
    INCOMPATIBLE_CONTRACT = pb.INCOMPATIBLE_CONTRACT
    SDK_UNSUPPORTED = pb.SDK_UNSUPPORTED

    @classmethod
    def of(cls, value: int) -> RejectReason:
        return _by_value(cls, value) or cls.UNSPECIFIED


class CallState(enum.Enum):
    """Where a call is in its life."""

    ADMITTED = pb.ADMITTED
    WAITING = pb.WAITING
    QUEUED = pb.QUEUED
    RUNNING = pb.RUNNING
    BACKOFF = pb.BACKOFF
    COMPLETED = pb.COMPLETED

    @classmethod
    def of(cls, value: int) -> CallState | None:
        return _by_value(cls, value)


_E = TypeVar("_E", bound=enum.Enum)


def _by_value(kind: type[_E], value: int) -> _E | None:
    try:
        return kind(value)
    except ValueError:
        return None


class ServerFrameKind(enum.Enum):
    """A frame of a call stream, in the words an error names it with."""

    ACCEPTED = "an accepted call"
    ITEM = "an item"
    CREDITS = "credits"
    PROGRESS = "progress"
    BRANCH = "a branch result"
    FINAL = "a final frame"
    MOVED = "a moved call"
    KEEPALIVE = "a keepalive"


class Violation(enum.Enum):
    """The ways a gateway breaks the protocol of a call; the value is what is said of it."""

    EMPTY_FRAME = "a server frame of the call's stream carries no frame"
    UNEXPECTED_FRAME = "the call's stream carried {}, which a call of its kind is never sent"
    BEFORE_ACCEPTED = "the call's stream carried {} before Ostrel accepted the call"
    PROGRESS_OUT_OF_RANGE = "the call reports progress of {} percent, which is more than a hundred"
    BRANCH_WITHOUT_OUTCOME = "the branch `{}` of the call carries no outcome"
    BRANCH_REPEATED = "one stream of the call carried the branch `{}` twice"
    BRANCH_CHANGED = "a stream of the call carried the branch `{}` with another result than before"
    BRANCH_NOT_IN_FINAL = (
        "the call's stream carried the branch `{}`, which its final frame does not list"
    )
    BRANCH_DIFFERS_FROM_FINAL = (
        "the call's final frame lists the branch `{}` with another result than its frame"
    )
    PAYLOAD_ON_A_STREAM_END = "the final frame of a call that answers in items carries a payload"
    ACCEPTED_TWICE = "the gateway accepted the call twice"
    ACCEPTED_AFTER_BRANCH = "the gateway accepted the call after it sent a branch of it"
    ATTACHED_ANOTHER_CALL = "the gateway attached the caller to `{}`, which is another call"
    COMPLETED_BEFORE_ACCEPTED = "the call's stream completed the call before Ostrel accepted it"
    ACCEPTED_NOT_A_CALL_ID = "the call `{}` the gateway accepted is no call id"
    ACCEPTED_WITHOUT_DEADLINE = "the call the gateway accepted carries no deadline"
    ACCEPTED_DEADLINE_NOT_A_TIME = (
        "the deadline of the call the gateway accepted is no point in time"
    )
    FINAL_WITHOUT_OUTCOME = "its final frame carries no outcome"
    APP_ERROR_WITHOUT_ERROR = "its final frame reports an error the op declares and no error"
    OUTCOME_UNREADABLE = "its final frame reports an outcome this sdk cannot read"
    STATUS_CALL_NOT_A_CALL_ID = (
        "the gateway reports the status of a call whose id `{}` is no call id"
    )
    STATUS_OP_NOT_AN_OP_ID = "the call `{}` the gateway reports the status of is of no op id"
    STATUS_DEADLINE_NOT_A_TIME = (
        "the deadline of the call the gateway reports the status of is no point in time"
    )
    STATUS_STATE_UNREADABLE = "the gateway reports a call in a state this sdk cannot read"


@dataclass(frozen=True)
class ProtocolViolation:
    """A gateway that broke the protocol of a call, and what it named when it did."""

    kind: Violation
    subject: str = ""

    @property
    def message(self) -> str:
        return self.kind.value.format(self.subject)

    def __str__(self) -> str:
        return self.message


class ProtocolBroken(Exception):  # noqa: N818
    """A gateway broke the protocol of a call, which the reader of its frames cannot go on past."""

    def __init__(self, violation: ProtocolViolation) -> None:
        super().__init__(violation.message)
        self.violation = violation


class _Break(enum.Enum):
    RPC = "the gateway ended the call's stream {}: {}"
    NO_NODE_ANSWERED = "no node answered within the time an attempt is given"
    CLOSED = "the gateway closed the call's stream without a final frame"
    SILENT = "the call's stream carried no frame for {}s, so the gateway serving it is gone"
    MOVED = "the node serving the call moved it elsewhere: {}"
    NEVER_WRITTEN = "no sending of the call reached a node: {}"


@dataclass(frozen=True)
class StreamBreak:
    """How a call's stream broke."""

    kind: _Break
    arguments: tuple[object, ...] = ()
    code: RpcCode | None = None
    """The status of the rpc the stream ended with, when that is how it broke."""

    @classmethod
    def rpc(cls, code: RpcCode, message: str) -> StreamBreak:
        return cls(_Break.RPC, (code.debug_name, message), code)

    @classmethod
    def no_node_answered(cls) -> StreamBreak:
        return cls(_Break.NO_NODE_ANSWERED)

    @classmethod
    def closed(cls) -> StreamBreak:
        return cls(_Break.CLOSED)

    @classmethod
    def silent(cls, seconds: int) -> StreamBreak:
        return cls(_Break.SILENT, (seconds,))

    @classmethod
    def moved(cls, reason: str) -> StreamBreak:
        return cls(_Break.MOVED, (reason,))

    @classmethod
    def never_written(cls, message: str) -> StreamBreak:
        """Every sending of the call was proven never written, so no node can have run it."""
        return cls(_Break.NEVER_WRITTEN, (message,))

    @property
    def is_never_written(self) -> bool:
        return self.kind is _Break.NEVER_WRITTEN

    @property
    def is_silent(self) -> bool:
        return self.kind is _Break.SILENT

    @property
    def is_no_node_answered(self) -> bool:
        return self.kind is _Break.NO_NODE_ANSWERED

    @property
    def message(self) -> str:
        return self.kind.value.format(*self.arguments)

    def __str__(self) -> str:
        return self.message


class _Why(enum.Enum):
    BEFORE_ACCEPTED = (
        "the call's stream broke before Ostrel accepted the call, which may have admitted it "
        "already"
    )
    REATTACH = "the sdk could not re-attach to the accepted call"
    DEADLINE_PASSED = "the call's deadline passed while the sdk was re-attaching to it"
    PROTOCOL = "the gateway broke the call protocol"
    UNAUTHENTICATED = "the caller has no access token"
    ATTACH_UNAUTHENTICATED = (
        "the sdk could not attach to the accepted call: the caller has no access token"
    )
    INVALID_REQUEST = "the sdk refused the request before sending it: {}"
    STREAM_LOST = "the call's stream broke, and a streaming call is never recovered"
    UNREADABLE_RESPONSE = "the result the responder sent cannot be read: {}"
    UNDECLARED_ERROR = "the responder reported `{}`, which the op does not declare"


@dataclass(frozen=True)
class Interruption:
    """A call the SDK ended itself, because no final frame of the gateway reached the caller."""

    why: _Why
    subject: str = ""
    cause: StreamBreak | ProtocolViolation | TokenError | None = None
    executed: Executed = Executed.UNSPECIFIED

    @classmethod
    def before_accepted(cls, cause: StreamBreak) -> Interruption:
        return cls(_Why.BEFORE_ACCEPTED, cause=cause)

    @classmethod
    def reattach(cls, cause: StreamBreak) -> Interruption:
        return cls(_Why.REATTACH, cause=cause)

    @classmethod
    def deadline_passed(cls) -> Interruption:
        return cls(_Why.DEADLINE_PASSED)

    @classmethod
    def protocol(cls, violation: ProtocolViolation) -> Interruption:
        return cls(_Why.PROTOCOL, cause=violation)

    @classmethod
    def unauthenticated(cls, cause: TokenError) -> Interruption:
        return cls(_Why.UNAUTHENTICATED, cause=cause)

    @classmethod
    def attach_unauthenticated(cls, cause: TokenError) -> Interruption:
        return cls(_Why.ATTACH_UNAUTHENTICATED, cause=cause)

    @classmethod
    def invalid_request(cls, detail: str) -> Interruption:
        return cls(_Why.INVALID_REQUEST, detail)

    @classmethod
    def stream_lost(cls, cause: StreamBreak) -> Interruption:
        return cls(_Why.STREAM_LOST, cause=cause)

    @classmethod
    def unreadable_response(cls, reason: str, executed: Executed) -> Interruption:
        return cls(_Why.UNREADABLE_RESPONSE, reason, executed=executed)

    @classmethod
    def undeclared_error(cls, type_name: str, executed: Executed) -> Interruption:
        return cls(_Why.UNDECLARED_ERROR, type_name, executed=executed)

    @property
    def is_unauthenticated(self) -> bool:
        return self.why is _Why.UNAUTHENTICATED

    @property
    def break_before_accepted(self) -> StreamBreak | None:
        """How the stream broke, for a call that ended because it broke before it was accepted."""
        if self.why is _Why.BEFORE_ACCEPTED and isinstance(self.cause, StreamBreak):
            return self.cause
        return None

    @property
    def message(self) -> str:
        own = self.why.value.format(self.subject)
        return own if self.cause is None else f"{own}: {self.cause}"


_OF_INTERRUPTION: dict[_Why, tuple[OutcomeCode, Executed, RejectReason, str]] = {
    _Why.BEFORE_ACCEPTED: (OutcomeCode.UNAVAILABLE, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
    _Why.REATTACH: (OutcomeCode.UNAVAILABLE, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
    _Why.ATTACH_UNAUTHENTICATED: (
        OutcomeCode.UNAVAILABLE,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
    ),
    _Why.STREAM_LOST: (
        OutcomeCode.STREAM_INTERRUPTED,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
    ),
    _Why.DEADLINE_PASSED: (
        OutcomeCode.DEADLINE_EXCEEDED,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
    ),
    _Why.PROTOCOL: (OutcomeCode.INTERNAL, Executed.UNKNOWN, RejectReason.UNSPECIFIED, ""),
    _Why.UNAUTHENTICATED: (
        OutcomeCode.REJECTED,
        Executed.NO,
        RejectReason.UNAUTHENTICATED,
        "",
    ),
    _Why.INVALID_REQUEST: (
        OutcomeCode.REJECTED,
        Executed.NO,
        RejectReason.INVALID_ARGUMENT,
        "",
    ),
    _Why.UNREADABLE_RESPONSE: (
        OutcomeCode.INTERNAL,
        Executed.UNSPECIFIED,
        RejectReason.UNSPECIFIED,
        INVALID_RESPONSE,
    ),
    _Why.UNDECLARED_ERROR: (
        OutcomeCode.RESPONDER_FAILED,
        Executed.UNSPECIFIED,
        RejectReason.UNSPECIFIED,
        UNDECLARED_ERROR,
    ),
}
_KEEPS_EXECUTED = frozenset({_Why.UNREADABLE_RESPONSE, _Why.UNDECLARED_ERROR})


class CallFailed(Exception):  # noqa: N818
    """A call that ended with no response and no error its op declares."""

    def __init__(  # noqa: PLR0913
        self,
        code: OutcomeCode,
        executed: Executed,
        reject_reason: RejectReason = RejectReason.UNSPECIFIED,
        *,
        detail: str = "",
        detail_code: str = "",
        attempts: int = 0,
        retry_after: float | None = None,
        interruption: Interruption | None = None,
    ) -> None:
        super().__init__(code, executed)
        self.code = code
        self.executed = executed
        self.reject_reason = reject_reason
        self.detail = detail
        self.detail_code = detail_code
        self.attempts = attempts
        self.retry_after = retry_after
        self.interruption = interruption

    @classmethod
    def interrupted(cls, interruption: Interruption) -> CallFailed:
        """The failure of a call the SDK ended itself."""
        code, executed, reason, detail_code = _OF_INTERRUPTION[interruption.why]
        cause = interruption.break_before_accepted
        if cause is not None and cause.is_never_written:
            executed = Executed.NO
        return cls(
            code,
            interruption.executed if interruption.why in _KEEPS_EXECUTED else executed,
            reason,
            detail=interruption.message,
            detail_code=detail_code,
            interruption=interruption,
        )

    def without_proof_of_nothing_written(self) -> CallFailed:
        """This failure when it claims that no sending of the call reached a node, as an earlier
        submission that may have been written to one does not allow: the same break, unknown."""
        cause = None if self.interruption is None else self.interruption.break_before_accepted
        if cause is None or not cause.is_never_written:
            return self
        message = str(cause.arguments[0])
        return CallFailed.interrupted(
            Interruption.before_accepted(StreamBreak.rpc(RpcCode.UNAVAILABLE, message))
        )

    @classmethod
    def of_outcome(cls, code: OutcomeCode, outcome: pb.Outcome) -> CallFailed:
        retry_after = None
        if outcome.HasField("retry_after"):
            span = outcome.retry_after
            seconds = span.seconds + span.nanos / 1e9
            retry_after = seconds if seconds >= 0 else None
        return cls(
            code,
            Executed.of(outcome.executed),
            RejectReason.of(outcome.reject_reason),
            detail=outcome.detail,
            detail_code=outcome.detail_code,
            attempts=outcome.attempts,
            retry_after=retry_after,
        )

    def __str__(self) -> str:
        head = f"the call ended {self.code.name}, executed {self.executed.name}"
        if self.detail and self.interruption is None:
            return f"{head}: {self.detail}"
        return head


@dataclass(frozen=True)
class Response:
    """The payload of a call that ended with a response."""

    payload: bytes


@dataclass(frozen=True)
class ReportedError:
    """An error the responder reported, which the op may declare."""

    type_name: str
    payload: bytes
    retryable: bool = False
    message: str = ""
    executed: Executed = Executed.UNSPECIFIED


Completion = Response | ReportedError | CallFailed


def completion_of_final(frame: pb.Final) -> Completion:
    """What the final frame of a call stream says the call ended with."""
    if not frame.HasField("outcome"):
        return _violated(Violation.FINAL_WITHOUT_OUTCOME)
    outcome = frame.outcome
    code = OutcomeCode.of(outcome.code)
    if code is None:
        return _violated(Violation.OUTCOME_UNREADABLE)
    if code is OutcomeCode.OK:
        return Response(frame.payload)
    if code is OutcomeCode.APP_ERROR:
        if not outcome.HasField("app_error"):
            return _violated(Violation.APP_ERROR_WITHOUT_ERROR)
        error = outcome.app_error
        return ReportedError(
            error.type,
            error.payload,
            retryable=error.retryable,
            message=error.message,
            executed=Executed.of(outcome.executed),
        )
    return CallFailed.of_outcome(code, outcome)


def _violated(violation: Violation) -> CallFailed:
    return CallFailed.interrupted(Interruption.protocol(ProtocolViolation(violation)))
