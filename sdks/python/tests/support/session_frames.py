"""The frames a node writes to a responder's Session, and the ids they name."""

from __future__ import annotations

from typing import TYPE_CHECKING

from ostrel.gateway.v1 import gateway_pb2 as pb
from support.manual_time import WALL_START

if TYPE_CHECKING:
    from collections.abc import Iterable, Mapping

    from google.protobuf.duration_pb2 import Duration
    from google.protobuf.timestamp_pb2 import Timestamp

SESSION = "s_1"
REG = "r_0192e0a0-7b3c-7000-8000-000000000001"
OTHER_REG = "r_0192e0a0-7b3c-7000-8000-000000000002"
CALL = "c_0192e0a0-7b3c-7000-8000-000000000001"
OTHER_CALL = "c_0192e0a0-7b3c-7000-8000-000000000002"
THIRD_CALL = "c_0192e0a0-7b3c-7000-8000-000000000003"
ALL_CAPABILITIES = ("drain_ack", "progress", "resume", "streams")
DEADLINE = WALL_START + 60.0


def set_duration(target: Duration, value: float) -> None:
    target.seconds = int(value)
    target.nanos = round((value - int(value)) * 1e9)


def set_time(target: Timestamp, value: float) -> None:
    target.seconds, target.nanos = divmod(round(value * 1e9), 1_000_000_000)


def attempt(call: str = CALL, number: int = 1, branch: str = "") -> pb.AttemptRef:
    return pb.AttemptRef(call_id=call, branch=branch, attempt=number)


def welcome(  # noqa: PLR0913
    *,
    session_id: str = SESSION,
    heartbeat: float | None = 10.0,
    lease: float | None = 30.0,
    capabilities: Iterable[str] = ALL_CAPABILITIES,
    gone: Iterable[pb.AttemptRef] = (),
    deprecated: bool = False,
) -> pb.SessionServerFrame:
    body = pb.Welcome(session_id=session_id, capabilities=list(capabilities), gone=list(gone))
    if heartbeat is not None:
        set_duration(body.heartbeat_interval, heartbeat)
    if lease is not None:
        set_duration(body.lease_ttl, lease)
    if deprecated:
        body.sdk_status = pb.DEPRECATED
    return pb.SessionServerFrame(welcome=body)


def registered(reg_ref: str = "registration", reg_id: str = REG) -> pb.SessionServerFrame:
    return pb.SessionServerFrame(registered=pb.Registered(reg_ref=reg_ref, reg_id=reg_id))


def register_failed(
    reg_ref: str = "registration",
    reason: int = pb.INCOMPATIBLE_CONTRACT,
    violations: Iterable[str] = (),
) -> pb.SessionServerFrame:
    failed = pb.RegisterFailed(reg_ref=reg_ref, violations=list(violations))
    failed.reason = reason  # type: ignore[assignment]
    return pb.SessionServerFrame(register_failed=failed)


def identity(identity_id: str = "billing", labels: Mapping[str, str] | None = None) -> pb.Identity:
    return pb.Identity(id=identity_id, labels=dict(labels or {}))


def invocation(  # noqa: PLR0913
    *,
    op: str = "acme.orders.v1.Orders/Create",
    call: str = CALL,
    number: int = 1,
    branch: str = "",
    reg_id: str | None = REG,
    payload: bytes | None = b"request",
    deadline: float | None = DEADLINE,
    time_left: float | None = None,
    pattern: int = pb.REQUEST_RESPONSE,
    client: pb.Identity | None = None,
) -> pb.SessionServerFrame:
    """An invocation of a unary op that a responder can run; a test changes what it wants."""
    body = pb.Invocation(op=op, ref=attempt(call, number, branch))
    body.exchange_pattern = pattern  # type: ignore[assignment]
    if reg_id is not None:
        body.reg_id = reg_id
    if payload is not None:
        body.payload = payload
    if deadline is not None:
        set_time(body.deadline, deadline)
    if time_left is not None:
        set_duration(body.time_left, time_left)
    body.client.CopyFrom(client or identity())
    return pb.SessionServerFrame(invocation=body)


def heartbeat_ack(
    registrations: Iterable[tuple[str, bool]] = (),
    attempts: Iterable[tuple[pb.AttemptRef, int, str]] = (),
) -> pb.SessionServerFrame:
    ack = pb.HeartbeatAck()
    for reg_id, live in registrations:
        ack.registrations.add(reg_id=reg_id, live=live)
    for ref, state, reason in attempts:
        entry = ack.attempts.add(cancel_reason=reason)
        entry.ref.CopyFrom(ref)
        entry.state = state  # type: ignore[assignment]
    return pb.SessionServerFrame(heartbeat_ack=ack)


def result_ack(
    ref: pb.AttemptRef | None = None, *, accepted: bool = True, retry: bool = False
) -> pb.SessionServerFrame:
    return pb.SessionServerFrame(
        result_ack=pb.ResultAck(ref=ref or attempt(), accepted=accepted, retry=retry)
    )


def cancel(ref: pb.AttemptRef | None = None, reason: str = "") -> pb.SessionServerFrame:
    return pb.SessionServerFrame(cancel=pb.CancelInvocation(ref=ref or attempt(), reason=reason))


def go_away(wait: float | None = None) -> pb.SessionServerFrame:
    body = pb.GoAway(reason="draining")
    if wait is not None:
        set_duration(body.reconnect_after, wait)
    return pb.SessionServerFrame(go_away=body)


def drained() -> pb.SessionServerFrame:
    return pb.SessionServerFrame(drained=pb.Drained())


def reauth_ok() -> pb.SessionServerFrame:
    return pb.SessionServerFrame(reauth_ok=pb.ReAuthOk())


def item(
    ref: pb.AttemptRef | None = None, seq: int = 1, payload: bytes = b"x"
) -> pb.SessionServerFrame:
    return pb.SessionServerFrame(
        item=pb.SessionItem(ref=ref or attempt(), seq=seq, payload=payload)
    )


def stream_credits(
    ref: pb.AttemptRef | None = None, items: int = 1, size: int = 0
) -> pb.SessionServerFrame:
    return pb.SessionServerFrame(
        stream_credits=pb.SessionCredits(ref=ref or attempt(), items=items, bytes=size)
    )


def half_close(ref: pb.AttemptRef | None = None, seq: int = 1) -> pb.SessionServerFrame:
    return pb.SessionServerFrame(half_close=pb.SessionHalfClose(ref=ref or attempt(), seq=seq))


def stream_end(
    ref: pb.AttemptRef | None = None, code: int | None = pb.STREAM_INTERRUPTED, detail: str = ""
) -> pb.SessionServerFrame:
    end = pb.StreamEnd(ref=ref or attempt())
    if code is not None:
        end.outcome.code = code  # type: ignore[assignment]
        end.outcome.detail_code = detail
    return pb.SessionServerFrame(stream_end=end)
