"""How a handler ended, in the terms the wire speaks: bytes, since the runtime holds no codec."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Response:
    """The encoded response of the op."""

    payload: bytes


@dataclass(frozen=True)
class DeclaredReply:
    """An error the op declares, as a handler reports it."""

    type_name: str
    payload: bytes
    retryable: bool = False
    """Whether the handler vouches that it committed nothing, so the attempt may be tried again."""
    message: str = ""
    """A human-readable message, which the node sanitizes before a caller sees it."""


@dataclass(frozen=True)
class Undeclared:
    """An error the op does not declare. `description` is for the responder's own log: the node is
    told only that the handler failed with an error the op does not declare."""

    description: str


@dataclass(frozen=True)
class CancelReported:
    """The handler stopped because its call was cancelled, which the node is told as it is."""


Handled = Response | DeclaredReply | Undeclared | CancelReported
