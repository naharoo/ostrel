"""What the gateway says of a call it holds: where it is in its life, and how it ended."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel.call import CallIdError, call_id, is_op_id
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import (
    CallState,
    Completion,
    ProtocolBroken,
    ProtocolViolation,
    Violation,
    completion_of_final,
)

if TYPE_CHECKING:
    from google.protobuf.timestamp_pb2 import Timestamp

_FIRST_SECOND = -62_135_596_800
_LAST_SECOND = 253_402_300_799
_NANOS = 1_000_000_000


def time_of(stamp: Timestamp) -> float | None:
    """`stamp` as seconds since the epoch, or None where it is no point in time."""
    if not _FIRST_SECOND <= stamp.seconds <= _LAST_SECOND or not 0 <= stamp.nanos < _NANOS:
        return None
    return stamp.seconds + stamp.nanos / _NANOS


@dataclass(frozen=True)
class CallSnapshot:
    """A call as the gateway reported it at one moment."""

    call_id: str
    op: str
    state: CallState
    cancel_requested: bool
    deadline: float | None
    completion: Completion | None


def snapshot_of(status: pb.CallStatus) -> CallSnapshot:
    """The snapshot `status` reports, or `ProtocolBroken` where it cannot be read."""
    state = CallState.of(status.state)
    if state is None:
        raise ProtocolBroken(ProtocolViolation(Violation.STATUS_STATE_UNREADABLE))
    try:
        identified = call_id(status.call_id)
    except CallIdError as error:
        violation = ProtocolViolation(Violation.STATUS_CALL_NOT_A_CALL_ID, status.call_id)
        raise ProtocolBroken(violation) from error
    if not is_op_id(status.op):
        raise ProtocolBroken(ProtocolViolation(Violation.STATUS_OP_NOT_AN_OP_ID, status.op))
    deadline = None
    if status.HasField("deadline"):
        deadline = time_of(status.deadline)
        if deadline is None:
            raise ProtocolBroken(ProtocolViolation(Violation.STATUS_DEADLINE_NOT_A_TIME))
    completion = None
    if status.HasField("outcome"):
        frame = pb.Final(outcome=status.outcome, payload=status.payload, branches=status.branches)
        completion = completion_of_final(frame)
    return CallSnapshot(
        call_id=identified,
        op=status.op,
        state=state,
        cancel_requested=status.cancel_requested,
        deadline=deadline,
        completion=completion,
    )
