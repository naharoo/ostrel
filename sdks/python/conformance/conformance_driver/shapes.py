"""What a result of the driver is made of: the JSON a scenario compares."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from ostrel.outcome import CallFailed, ReportedError, Response

if TYPE_CHECKING:
    from ostrel.handle import BranchResult, Collected
    from ostrel.outcome import Completion
    from ostrel.snapshot import CallSnapshot

Shape = dict[str, Any]


class DriverError(Exception):
    """A command that ends with an error, which a scenario may expect."""

    def __init__(self, payload: Shape) -> None:
        super().__init__(str(payload))
        self.payload = payload


def refusal(kind: str, message: object) -> DriverError:
    return DriverError({"kind": kind, "message": str(message)})


def text_of(payload: bytes) -> str:
    return payload.decode("utf-8", errors="replace")


def failure_shape(failure: CallFailed) -> Shape:
    return {
        "code": failure.code.name,
        "executed": failure.executed.name,
        "reject_reason": failure.reject_reason.name,
        "detail": failure.detail,
        "detail_code": failure.detail_code,
        "attempts": failure.attempts,
        "retry_after_ms": None if failure.retry_after is None else int(failure.retry_after * 1000),
    }


def declared_shape(declared: ReportedError) -> Shape:
    return {
        "type": declared.type_name,
        "payload": text_of(declared.payload),
        "retryable": declared.retryable,
        "message": declared.message,
        "executed": declared.executed.name,
    }


def completion_shape(completion: Completion) -> Shape:
    if isinstance(completion, Response):
        return {"response": text_of(completion.payload)}
    if isinstance(completion, ReportedError):
        return {"declared": declared_shape(completion)}
    return {"failed": failure_shape(completion)}


def snapshot_shape(snapshot: CallSnapshot) -> Shape:
    return {
        "call_id": snapshot.call_id,
        "op": snapshot.op,
        "state": snapshot.state.name,
        "cancel_requested": snapshot.cancel_requested,
        "completion": None
        if snapshot.completion is None
        else completion_shape(snapshot.completion),
    }


def branch_shape(branch: BranchResult[Any]) -> Shape:
    return {"group": branch.group, "completion": completion_shape(branch.completion)}


def collected_shape(collected: Collected[Any]) -> Shape:
    return {
        "collected": {
            "outcome": completion_shape(collected.outcome),
            "branches": [branch_shape(branch) for branch in collected.branches],
        }
    }
