"""How a Session ended, which decides what the responder does next."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from ostrel.outcome import RpcCode


@dataclass(frozen=True)
class Rpc:
    """The node ended the session with a status."""

    code: RpcCode
    message: str

    def __str__(self) -> str:
        return f"the node ended the session {self.code.name}: {self.message}"


@dataclass(frozen=True)
class Closed:
    def __str__(self) -> str:
        return "the node closed the session"


@dataclass(frozen=True)
class Silent:
    without_a_frame: float

    def __str__(self) -> str:
        return f"the node sent no frame for {int(self.without_a_frame)}s, so it is gone"


@dataclass(frozen=True)
class Stalled:
    def __str__(self) -> str:
        return "the node stopped reading the session"


@dataclass(frozen=True)
class RegistrationLost:
    def __str__(self) -> str:
        return "the node no longer holds the registration"


Broken = Rpc | Closed | Silent | Stalled | RegistrationLost
"""Why a Session stopped carrying frames, with nothing wrong in what it carried."""


@dataclass(frozen=True)
class EndedDrained:
    """The responder shut down in order, and the node knows."""


@dataclass(frozen=True)
class EndedGoAway:
    """The node asks the responder to continue elsewhere."""

    wait: float


@dataclass(frozen=True)
class EndedBroken:
    broken: Broken


@dataclass(frozen=True)
class EndedFailed:
    """What no other node would answer differently."""

    error: Exception


Ended = EndedDrained | EndedGoAway | EndedBroken | EndedFailed


class EndSession(Exception):  # noqa: N818
    """Raised inside a Session to end it as `ended` says."""

    def __init__(self, ended: Ended) -> None:
        super().__init__(str(ended.broken) if isinstance(ended, EndedBroken) else str(ended))
        self.ended = ended
