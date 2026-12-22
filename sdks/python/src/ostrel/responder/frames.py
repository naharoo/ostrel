"""The frames of a responder's Session: the ones this runtime writes, and the ones it reads and what
each says."""

from __future__ import annotations

import enum
from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel import metadata
from ostrel.call import is_op_id
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import OutcomeCode, RejectReason
from ostrel.responder.attributes import Attributes
from ostrel.responder.details import CallDetails, ForwardedToken, Identity
from ostrel.responder.ids import AttemptRef, AttemptRefError, attempt_ref, reg_id
from ostrel.responder.pattern import UNLIMITED_ITEM_BYTES, StreamKind, StreamStart
from ostrel.responder.reported import Reported, to_wire
from ostrel.responder.violation import SessionViolation, SessionViolationKind
from ostrel.snapshot import time_of

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Mapping

    from google.protobuf.duration_pb2 import Duration

_NANOS = 1e9


def _frame(**one: object) -> pb.SessionClientFrame:
    return pb.SessionClientFrame(**one)  # type: ignore[arg-type]


def wire_attempt(attempt: AttemptRef) -> pb.AttemptRef:
    return pb.AttemptRef(call_id=attempt.call_id, branch=attempt.branch, attempt=attempt.attempt)


def resume(
    previous_session_id: str, registrations: Iterable[pb.Register], in_flight: Iterable[AttemptRef]
) -> pb.Resume:
    """What a `Hello` names to resume: the last Session, its registrations and the attempts held."""
    return pb.Resume(
        previous_session_id=previous_session_id,
        registrations=registrations,
        in_flight=[wire_attempt(attempt) for attempt in in_flight],
    )


def hello(resumed: pb.Resume | None) -> pb.SessionClientFrame:
    frame = metadata.hello()
    if resumed is not None:
        frame.resume.CopyFrom(resumed)
    return _frame(hello=frame)


def register(body: pb.Register) -> pb.SessionClientFrame:
    return _frame(register=body)


def grant(registration: str, invocations: int) -> pb.SessionClientFrame:
    return _frame(grant=pb.GrantInvocations(reg_id=registration, n=invocations))


def heartbeat(in_flight: Iterable[AttemptRef]) -> pb.SessionClientFrame:
    entries = [pb.AttemptHeartbeat(ref=wire_attempt(attempt)) for attempt in in_flight]
    return _frame(heartbeat=pb.Heartbeat(in_flight=entries))


def progress_heartbeat(
    attempt: AttemptRef, percent: int | None, message: str
) -> pb.SessionClientFrame:
    """The heartbeat that carries what one attempt reported, and no other attempt."""
    progress = pb.Progress(message=message)
    if percent is not None:
        progress.percent = percent
    entry = pb.AttemptHeartbeat(ref=wire_attempt(attempt), progress=progress)
    return _frame(heartbeat=pb.Heartbeat(in_flight=[entry]))


def result(attempt: AttemptRef, reported: Reported) -> pb.SessionClientFrame:
    return _frame(result=to_wire(reported, attempt))


def stream_item(attempt: AttemptRef, seq: int, payload: bytes) -> pb.SessionClientFrame:
    """One item of a stream, which the responder writes to the channel `down`."""
    return _frame(item=pb.SessionItem(ref=wire_attempt(attempt), seq=seq, payload=payload))


def stream_credits(attempt: AttemptRef, items: int, size: int) -> pb.SessionClientFrame:
    """What the responder grants its caller to send on `up`, added to what it granted before."""
    return _frame(
        stream_credits=pb.SessionCredits(ref=wire_attempt(attempt), items=items, bytes=size)
    )


def drain() -> pb.SessionClientFrame:
    return _frame(drain=pb.Drain())


def deregister(registration: str) -> pb.SessionClientFrame:
    return _frame(deregister=pb.Deregister(reg_id=registration))


def reauth(access_token: str) -> pb.SessionClientFrame:
    return _frame(reauth=pb.ReAuth(access_token=access_token))


# --- what the node writes ---


@dataclass(frozen=True)
class Welcome:
    """What a `Welcome` tells the responder about the session it opened."""

    session_id: str
    lease_ttl: float
    """How long a node holds a lease nothing renewed."""
    heartbeat_interval: float
    capabilities: tuple[str, ...]
    deprecated: bool
    gone: tuple[AttemptRef, ...]
    """The attempts of a resumed session that ended while the responder was away."""

    def lists(self, capability: str) -> bool:
        """Whether the node lists a capability, which a responder uses only when it lists it too."""
        return capability in self.capabilities


@dataclass(frozen=True)
class Registered:
    reg_ref: str
    reg_id: str


@dataclass(frozen=True)
class RegisterFailed:
    reg_ref: str
    reason: RejectReason
    violations: list[str]


@dataclass(frozen=True)
class AttemptRunning:
    pass


@dataclass(frozen=True)
class AttemptCancelRequested:
    reason: str


@dataclass(frozen=True)
class AttemptGone:
    pass


AttemptStatus = AttemptRunning | AttemptCancelRequested | AttemptGone


@dataclass(frozen=True)
class HeartbeatAck:
    registrations: list[tuple[str, bool]]
    """Each registration the node holds, and whether it is live."""
    attempts: list[tuple[AttemptRef, AttemptStatus]]


@dataclass(frozen=True)
class ResultAck:
    attempt: AttemptRef
    accepted: bool
    retry: bool


@dataclass(frozen=True)
class Cancel:
    attempt: AttemptRef
    reason: str


@dataclass(frozen=True)
class ReAuthed:
    pass


@dataclass(frozen=True)
class GoAway:
    reconnect_after: float | None


@dataclass(frozen=True)
class Drained:
    """The node claims no more invocations for the Session and has sent every one it claimed."""


@dataclass(frozen=True)
class StreamItem:
    """One item the caller sent on the channel `up`."""

    attempt: AttemptRef
    seq: int
    payload: bytes


@dataclass(frozen=True)
class StreamCredits:
    """What the caller added to the grant of the channel `down`."""

    attempt: AttemptRef
    items: int
    size: int


@dataclass(frozen=True)
class StreamHalfClose:
    """The caller sent nothing more on `up`: the marker is numbered `seq`."""

    attempt: AttemptRef
    seq: int


@dataclass(frozen=True)
class StreamEnd:
    """The node ended the stream of the attempt."""

    attempt: AttemptRef
    code: OutcomeCode
    detail_code: str


@dataclass(frozen=True)
class Invoked:
    """An invocation the runtime can run."""

    reg_id: str
    """The registration the node claimed the invocation for."""
    op: str
    payload: bytes
    details: CallDetails
    time_left: float | None
    """What the attempt has left as the node told it, when the node tells it."""
    stream: StreamStart | None
    """What the invocation says about the channels of a streaming call; none for a unary one."""
    trace: pb.TraceContext | None
    """The context of the attempt span, which the handler's span is a child of."""


class InvocationFault(enum.Enum):
    NO_ATTEMPT = "the invocation names no attempt"
    ATTEMPT_UNREADABLE = "the invocation names an attempt that is no attempt"
    OP_UNREADABLE = "the invocation names an op that is no op id"
    REGISTRATION_UNREADABLE = "the invocation names a registration that is no registration id"
    NO_DEADLINE = "the invocation carries no deadline"
    DEADLINE_NOT_A_TIME = "the deadline of the invocation is no point in time"
    TIME_LEFT_NEGATIVE = "the time the invocation says its attempt has left is negative"
    NO_CLIENT = "the invocation names no client identity"
    EXCHANGE_PATTERN_UNREADABLE = "the invocation names no exchange pattern this sdk knows"
    NO_REQUEST = "the invocation of a request-stream carries no request"

    def __str__(self) -> str:
        return self.value


@dataclass(frozen=True)
class UnreadableInvocation:
    """An invocation the runtime cannot run, and the attempt it can still report as failed when it
    can tell which one it is."""

    attempt: AttemptRef | None
    reg_id: str | None
    """The registration the invocation names, when it names one that is an id."""
    fault: InvocationFault


Served = (
    Welcome
    | Registered
    | RegisterFailed
    | Invoked
    | UnreadableInvocation
    | HeartbeatAck
    | ResultAck
    | Cancel
    | ReAuthed
    | GoAway
    | Drained
    | StreamItem
    | StreamCredits
    | StreamHalfClose
    | StreamEnd
)

_NAMES = {
    "welcome": "a Welcome",
    "registered": "a Registered",
    "register_failed": "a RegisterFailed",
    "invocation": "an Invocation",
    "heartbeat_ack": "a HeartbeatAck",
    "result_ack": "a ResultAck",
    "cancel": "a CancelInvocation",
    "item": "an item",
    "stream_credits": "stream credits",
    "half_close": "a half-close",
    "stream_end": "a stream end",
    "reauth_ok": "a ReAuthOk",
    "go_away": "a GoAway",
    "drained": "a Drained",
}

_KINDS = {
    pb.REQUEST_STREAM: StreamKind.REQUEST_STREAM,
    pb.STREAM_REQUEST: StreamKind.STREAM_REQUEST,
    pb.CHANNEL: StreamKind.CHANNEL,
}


def name_of(frame: pb.SessionServerFrame) -> str:
    """What a violation calls a server frame by."""
    kind = frame.WhichOneof("frame")
    assert kind is not None  # noqa: S101
    return _NAMES[kind]


def _duration(wire: Duration) -> float | None:
    seconds = wire.seconds + wire.nanos / _NANOS
    return None if seconds < 0 else seconds


def _positive(wire: pb.Welcome, field: str) -> float | None:
    if not wire.HasField(field):
        return None
    seconds = _duration(getattr(wire, field))
    return seconds if seconds else None


def _attempt_of(named: pb.AttemptRef) -> AttemptRef:
    try:
        return attempt_ref(named.call_id, named.branch, named.attempt)
    except AttemptRefError as error:
        raise SessionViolation(
            SessionViolationKind.ATTEMPT_UNREADABLE, attempt=str(error)
        ) from None


def _attempt_named(holder: pb.SessionServerFrame, field: str) -> AttemptRef:
    body = getattr(holder, field)
    if not body.HasField("ref"):
        raise SessionViolation(SessionViolationKind.NO_ATTEMPT)
    return _attempt_of(body.ref)


def _reg_id_of(named: str) -> str:
    try:
        return reg_id(named)
    except ValueError:
        raise SessionViolation(SessionViolationKind.REG_ID_UNREADABLE, reg_id=named) from None


def _welcomed(wire: pb.Welcome) -> Welcome:
    if not wire.session_id:
        raise SessionViolation(SessionViolationKind.WELCOME_WITHOUT_SESSION_ID)
    heartbeat_interval = _positive(wire, "heartbeat_interval")
    if heartbeat_interval is None:
        raise SessionViolation(SessionViolationKind.WELCOME_HEARTBEAT_INTERVAL)
    lease_ttl = _positive(wire, "lease_ttl")
    if lease_ttl is None:
        raise SessionViolation(SessionViolationKind.WELCOME_LEASE_TTL)
    return Welcome(
        session_id=wire.session_id,
        lease_ttl=lease_ttl,
        heartbeat_interval=heartbeat_interval,
        capabilities=tuple(wire.capabilities),
        deprecated=wire.sdk_status == pb.DEPRECATED,
        gone=tuple(_attempt_of(named) for named in wire.gone),
    )


def first_welcome(frame: pb.SessionServerFrame) -> Welcome:
    """The first frame of a session, which must be a `Welcome`."""
    kind = frame.WhichOneof("frame")
    if kind is None:
        raise SessionViolation(SessionViolationKind.EMPTY_FRAME)
    if kind != "welcome":
        raise SessionViolation(SessionViolationKind.FIRST_FRAME_NOT_WELCOME, frame=_NAMES[kind])
    return _welcomed(frame.welcome)


def _heartbeat_ack(ack: pb.HeartbeatAck) -> HeartbeatAck:
    registrations = [(_reg_id_of(state.reg_id), state.live) for state in ack.registrations]
    attempts: list[tuple[AttemptRef, AttemptStatus]] = []
    for state in ack.attempts:
        if not state.HasField("ref"):
            raise SessionViolation(SessionViolationKind.NO_ATTEMPT)
        attempt = _attempt_of(state.ref)
        if state.state == pb.AttemptState.RUNNING:
            attempts.append((attempt, AttemptRunning()))
        elif state.state == pb.AttemptState.CANCEL_REQUESTED:
            attempts.append((attempt, AttemptCancelRequested(state.cancel_reason)))
        elif state.state == pb.AttemptState.GONE:
            attempts.append((attempt, AttemptGone()))
        else:
            raise SessionViolation(SessionViolationKind.ATTEMPT_STATE_UNREADABLE)
    return HeartbeatAck(registrations, attempts)


def _stream_end(frame: pb.SessionServerFrame) -> StreamEnd:
    attempt = _attempt_named(frame, "stream_end")
    if not frame.stream_end.HasField("outcome"):
        return StreamEnd(attempt, OutcomeCode.STREAM_INTERRUPTED, "")
    outcome = frame.stream_end.outcome
    code = OutcomeCode.of(outcome.code) or OutcomeCode.STREAM_INTERRUPTED
    return StreamEnd(attempt, code, outcome.detail_code)


def _go_away(wire: pb.GoAway) -> GoAway:
    wait = _duration(wire.reconnect_after) if wire.HasField("reconnect_after") else None
    return GoAway(wait)


def _registered(frame: pb.SessionServerFrame) -> Served:
    return Registered(frame.registered.reg_ref, _reg_id_of(frame.registered.reg_id))


def _register_failed(frame: pb.SessionServerFrame) -> Served:
    failed = frame.register_failed
    reason = RejectReason.of(failed.reason)
    return RegisterFailed(failed.reg_ref, reason, list(failed.violations))


def _result_ack(frame: pb.SessionServerFrame) -> Served:
    ack = frame.result_ack
    return ResultAck(_attempt_named(frame, "result_ack"), ack.accepted, ack.retry)


def _cancel(frame: pb.SessionServerFrame) -> Served:
    return Cancel(_attempt_named(frame, "cancel"), frame.cancel.reason)


def _item(frame: pb.SessionServerFrame) -> Served:
    return StreamItem(_attempt_named(frame, "item"), frame.item.seq, frame.item.payload)


def _stream_credits(frame: pb.SessionServerFrame) -> Served:
    granted = frame.stream_credits
    attempt = _attempt_named(frame, "stream_credits")
    return StreamCredits(attempt, granted.items, granted.bytes)


def _half_close(frame: pb.SessionServerFrame) -> Served:
    return StreamHalfClose(_attempt_named(frame, "half_close"), frame.half_close.seq)


_READERS: dict[str, Callable[[pb.SessionServerFrame], Served]] = {
    "welcome": lambda frame: _welcomed(frame.welcome),
    "registered": _registered,
    "register_failed": _register_failed,
    "invocation": lambda frame: _invoked(frame.invocation),
    "heartbeat_ack": lambda frame: _heartbeat_ack(frame.heartbeat_ack),
    "result_ack": _result_ack,
    "cancel": _cancel,
    "reauth_ok": lambda _frame: ReAuthed(),
    "go_away": lambda frame: _go_away(frame.go_away),
    "drained": lambda _frame: Drained(),
    "item": _item,
    "stream_credits": _stream_credits,
    "half_close": _half_close,
    "stream_end": _stream_end,
}


def served_of(frame: pb.SessionServerFrame) -> Served:
    """What `frame` says, or `SessionViolation` where it breaks the protocol."""
    kind = frame.WhichOneof("frame")
    if kind is None:
        raise SessionViolation(SessionViolationKind.EMPTY_FRAME)
    return _READERS[kind](frame)


def by_name(pairs: Mapping[str, str]) -> dict[str, str]:
    """What the node sent as a map, in name order, which is the order a `BTreeMap` lists it in."""
    return dict(sorted(pairs.items()))


def _identity_of(wire: pb.Identity) -> Identity:
    attributes = Attributes.of(wire.attributes) if wire.attributes else None
    return Identity(wire.id, by_name(wire.labels), attributes)


def _stream_start(wire: pb.Invocation, kind: StreamKind) -> StreamStart:
    limits = wire.stream if wire.HasField("stream") else None
    return StreamStart(
        kind=kind,
        first_item_carried=kind is not StreamKind.REQUEST_STREAM and wire.HasField("payload"),
        credits=wire.initial_credits,
        credit_bytes=wire.initial_credit_bytes,
        max_item_bytes=UNLIMITED_ITEM_BYTES if limits is None else limits.max_item_bytes,
        max_items=(limits.max_items or None) if limits is not None else None,
    )


@dataclass(frozen=True)
class _Runnable:
    registration: str
    deadline: float
    attempt_deadline: float | None
    time_left: float | None
    kind: StreamKind | None


def _deadlines(wire: pb.Invocation) -> tuple[float, float | None] | InvocationFault:
    if not wire.HasField("deadline"):
        return InvocationFault.NO_DEADLINE
    deadline = time_of(wire.deadline)
    if deadline is None:
        return InvocationFault.DEADLINE_NOT_A_TIME
    if not wire.HasField("attempt_deadline"):
        return deadline, None
    own = time_of(wire.attempt_deadline)
    if own is None:
        return InvocationFault.DEADLINE_NOT_A_TIME
    return min(deadline, own), own


def _time_left(wire: pb.Invocation) -> float | InvocationFault | None:
    if not wire.HasField("time_left"):
        return None
    left = _duration(wire.time_left)
    return InvocationFault.TIME_LEFT_NEGATIVE if left is None else left


def _named(wire: pb.Invocation, registration: str | None) -> str | InvocationFault:
    """The registration an invocation names, or what is wrong with its op or its registration."""
    if not is_op_id(wire.op):
        return InvocationFault.OP_UNREADABLE
    if registration is None:
        return InvocationFault.REGISTRATION_UNREADABLE
    return registration


def _content_fault(wire: pb.Invocation) -> InvocationFault | None:
    if not wire.HasField("client"):
        return InvocationFault.NO_CLIENT
    if wire.exchange_pattern != pb.REQUEST_RESPONSE and wire.exchange_pattern not in _KINDS:
        return InvocationFault.EXCHANGE_PATTERN_UNREADABLE
    if wire.exchange_pattern == pb.REQUEST_STREAM and not wire.HasField("payload"):
        return InvocationFault.NO_REQUEST
    return None


def _runnable(wire: pb.Invocation, registration: str | None) -> _Runnable | InvocationFault:
    """What a responder needs of an invocation to run it, or why it cannot."""
    named = _named(wire, registration)
    if isinstance(named, InvocationFault):
        return named
    deadlines = _deadlines(wire)
    if isinstance(deadlines, InvocationFault):
        return deadlines
    left = _time_left(wire)
    if isinstance(left, InvocationFault):
        return left
    fault = _content_fault(wire)
    if fault is not None:
        return fault
    kind = _KINDS.get(wire.exchange_pattern)
    return _Runnable(named, deadlines[0], deadlines[1], left, kind)


def _registration_of(text: str) -> str | None:
    try:
        return reg_id(text)
    except ValueError:
        return None


def _invoked(wire: pb.Invocation) -> Served:
    registration = _registration_of(wire.reg_id)
    if not wire.HasField("ref"):
        return UnreadableInvocation(None, registration, InvocationFault.NO_ATTEMPT)
    try:
        attempt = attempt_ref(wire.ref.call_id, wire.ref.branch, wire.ref.attempt)
    except AttemptRefError:
        return UnreadableInvocation(None, registration, InvocationFault.ATTEMPT_UNREADABLE)
    runnable = _runnable(wire, registration)
    if isinstance(runnable, InvocationFault):
        return UnreadableInvocation(attempt, registration, runnable)
    details = CallDetails(
        attempt=attempt,
        deadline=runnable.deadline,
        attempt_deadline=runnable.attempt_deadline,
        declared_errors=tuple(wire.declared_errors),
        request_type=wire.request_type,
        response_type=wire.response_type,
        idempotency_key=wire.idempotency_key or None,
        metadata=by_name(wire.metadata),
        client=_identity_of(wire.client),
        user=_identity_of(wire.user) if wire.user.id else None,
        tenant=wire.tenant,
        forwarded_token=ForwardedToken(wire.forwarded_token) if wire.forwarded_token else None,
    )
    return Invoked(
        reg_id=runnable.registration,
        op=wire.op,
        payload=wire.payload,
        details=details,
        time_left=runnable.time_left,
        stream=None if runnable.kind is None else _stream_start(wire, runnable.kind),
        trace=wire.trace if wire.HasField("trace") else None,
    )
