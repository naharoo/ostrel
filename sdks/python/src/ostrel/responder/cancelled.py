"""Why an attempt is being stopped, which a handler that stops cooperates with."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING, ClassVar

if TYPE_CHECKING:
    from ostrel.outcome import OutcomeCode


@dataclass(frozen=True)
class Requested:
    """The call was cancelled, or the node stopped the attempt for another reason it names."""

    reason: str = ""
    name: ClassVar[str] = "requested"

    def __str__(self) -> str:
        if self.reason:
            return f"the call was cancelled: {self.reason}"
        return "the call was cancelled"


@dataclass(frozen=True)
class DeadlinePassed:
    name: ClassVar[str] = "deadline_passed"

    def __str__(self) -> str:
        return "the attempt's deadline passed"


@dataclass(frozen=True)
class Gone:
    """The node no longer holds the attempt: its result was accepted or another attempt won, its
    lease expired, or the call is over."""

    name: ClassVar[str] = "gone"

    def __str__(self) -> str:
        return "the attempt has ended on the node"


@dataclass(frozen=True)
class DrainTimeout:
    """The responder is shutting down and waited as long as it was told to."""

    name: ClassVar[str] = "drain_timeout"

    def __str__(self) -> str:
        return "the responder's drain timeout passed"


@dataclass(frozen=True)
class StreamEnded:
    """The node ended the stream of the call, which no cancel it sent says: an idle timeout, an
    interruption or a limit the stream broke."""

    code: OutcomeCode
    detail_code: str = ""
    name: ClassVar[str] = "stream_ended"

    def __str__(self) -> str:
        text = f"the node ended the stream: {self.code.name}"
        return f"{text} ({self.detail_code})" if self.detail_code else text


@dataclass(frozen=True)
class SessionLost:
    """The Session that carried the stream was lost. A stream is never resumed, so the handler's
    channels are closed and its result is never sent."""

    name: ClassVar[str] = "session_lost"

    def __str__(self) -> str:
        return "the session that carried the stream was lost"


Cancelled = Requested | DeadlinePassed | Gone | DrainTimeout | StreamEnded | SessionLost
