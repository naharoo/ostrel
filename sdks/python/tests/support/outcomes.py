"""Reading how a call was ended, through the typed interruption and in its words."""

from __future__ import annotations

from typing import TYPE_CHECKING

from ostrel.outcome import ProtocolViolation, StreamBreak

if TYPE_CHECKING:
    from ostrel.outcome import CallFailed, Interruption


def interruption_of(failure: CallFailed) -> Interruption:
    """How the SDK ended the call, as the value that tells one ending from another."""
    assert failure.interruption is not None
    return failure.interruption


def why(failure: CallFailed) -> str:
    """What the SDK says it ended the call for."""
    return interruption_of(failure).message


def violation_of(failure: CallFailed) -> ProtocolViolation:
    """The violation of the protocol the call ended for."""
    cause = interruption_of(failure).cause
    assert isinstance(cause, ProtocolViolation)
    return cause


def break_of(failure: CallFailed) -> StreamBreak:
    """How the stream of the call broke, for a call that ended because it did."""
    cause = interruption_of(failure).cause
    assert isinstance(cause, StreamBreak)
    return cause
