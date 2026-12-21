"""How the node's frames fail to form a Session a responder can serve."""

from __future__ import annotations

import enum


class SessionViolationKind(enum.Enum):
    EMPTY_FRAME = "a server frame of the session carries no frame"
    FIRST_FRAME_NOT_WELCOME = "the session's first frame is {frame}, not a Welcome"
    WELCOME_TWICE = "the node welcomed the session twice"
    WELCOME_WITHOUT_SESSION_ID = "the Welcome names no session id"
    WELCOME_HEARTBEAT_INTERVAL = "the Welcome names no positive heartbeat interval"
    WELCOME_LEASE_TTL = "the Welcome names no positive lease ttl"
    NO_ATTEMPT = "a frame of the session names no attempt"
    ATTEMPT_UNREADABLE = "the session names `{attempt}`, which is no attempt"
    REG_ID_UNREADABLE = "the session names `{reg_id}`, which is no registration"
    ATTEMPT_STATE_UNREADABLE = "a HeartbeatAck reports an attempt in a state this sdk cannot read"
    UNEXPECTED_FRAME = "the session carried {frame}, which a responder of unary ops never receives"
    CREDITS_UNREQUESTED = "the node sent an invocation the responder granted no credit for"


class SessionViolation(Exception):  # noqa: N818
    """The node's frames break the Session protocol."""

    def __init__(self, kind: SessionViolationKind, **named: str) -> None:
        super().__init__(kind.value.format(**named))
        self.kind = kind
        self._named = named

    @classmethod
    def drained_unasked(cls) -> SessionViolation:
        """A `Drained` answering a `Drain` the responder never sent."""
        return cls(SessionViolationKind.UNEXPECTED_FRAME, frame="a Drained")

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, SessionViolation):
            return NotImplemented
        return (self.kind, self._named) == (other.kind, other._named)

    def __hash__(self) -> int:
        return hash((self.kind, tuple(sorted(self._named.items()))))
