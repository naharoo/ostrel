"""What the node told the runtime about an invocation, besides its request."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Mapping

    from ostrel.responder.attributes import Attributes
    from ostrel.responder.ids import AttemptRef


@dataclass(frozen=True)
class Identity:
    """A client or an end user, as the node identified it."""

    id: str
    labels: Mapping[str, str]
    attributes: Attributes | None


class ForwardedToken:
    """The token of the end user a call is made for, which an op that forwards it passes on.

    Never printed.
    """

    def __init__(self, token: str) -> None:
        self._token = token

    def expose(self) -> str:
        return self._token

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, ForwardedToken):
            return NotImplemented
        return self._token == other._token

    def __hash__(self) -> int:
        return hash(self._token)

    def __repr__(self) -> str:
        return "ForwardedToken(<redacted>)"


@dataclass(frozen=True)
class CallDetails:
    """Everything the invocation told the runtime about the call, besides the request."""

    attempt: AttemptRef
    deadline: float
    attempt_deadline: float | None
    declared_errors: tuple[str, ...]
    request_type: str
    response_type: str
    idempotency_key: str | None
    metadata: Mapping[str, str]
    client: Identity
    user: Identity | None
    tenant: str
    forwarded_token: ForwardedToken | None = field(default=None, repr=False)
