"""Reading how a call was ended, in the words an interruption says it."""

from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from ostrel.outcome import CallFailed


def why(failure: CallFailed) -> str:
    """What the SDK says it ended the call for."""
    assert failure.interruption is not None
    return failure.interruption.message
