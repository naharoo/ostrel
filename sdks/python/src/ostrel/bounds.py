"""The bounds of a client's connections and of the attempts it makes on them."""

from __future__ import annotations

import math
from dataclasses import dataclass, replace

DEFAULT_CONNECT = 10.0
DEFAULT_ATTEMPT = 10.0
DEFAULT_SESSION_OPEN_START = 2.0
DEFAULT_SESSION_OPEN_CAP = 10.0
DEFAULT_MAX_DECODING_MESSAGE_BYTES = 32 * 1024 * 1024


class BoundsError(ValueError):
    """A set of bounds cannot hold."""


@dataclass(frozen=True, kw_only=True)
class Bounds:
    """How long a client waits for a node, in seconds, and the largest message it takes."""

    connect: float = DEFAULT_CONNECT
    """How long one attempt to connect to a node may take."""

    attempt: float = DEFAULT_ATTEMPT
    """How long one attempt to open a stream on a call a node accepted, to open a `Session`, or
    to begin an `Invoke`, a `Cancel` or a `GetCall` may take before its connection is given up.
    A call's own deadline shortens it for a call's `Invoke`."""

    session_open_start: float = DEFAULT_SESSION_OPEN_START
    """How long the first attempt to open a Responder's `Session` may take, and the first after one
    a node answered; each one after an attempt no node answered waits twice as long as the one
    before."""

    session_open_cap: float = DEFAULT_SESSION_OPEN_CAP
    """The longest an attempt to open a `Session` waits, whatever the attempts before it."""

    max_decoding_message_bytes: int = DEFAULT_MAX_DECODING_MESSAGE_BYTES
    """The largest message the client decodes from a node."""

    def with_connect(self, connect: float) -> Bounds:
        return replace(self, connect=connect)

    def with_attempt(self, attempt: float) -> Bounds:
        return replace(self, attempt=attempt)

    def with_session_open(self, start: float, cap: float) -> Bounds:
        return replace(self, session_open_start=start, session_open_cap=cap)

    def with_max_decoding_message_bytes(self, limit: int) -> Bounds:
        return replace(self, max_decoding_message_bytes=limit)

    def check(self) -> None:
        """Raises `BoundsError` unless the bounds can hold: every wait is a positive number of
        seconds, the decoding limit takes a message, and the first attempt to open a Session
        does not wait longer than the cap of every attempt."""
        for bound, wait in (
            ("connect", self.connect),
            ("attempt", self.attempt),
            ("session opening start", self.session_open_start),
            ("session opening cap", self.session_open_cap),
        ):
            if not (math.isfinite(wait) and wait > 0):
                message = f"the {bound} bound is nothing: a client would give up before it began"
                raise BoundsError(message)
        if self.max_decoding_message_bytes <= 0:
            message = "the decoding limit bound is nothing: a client would take no message"
            raise BoundsError(message)
        if self.session_open_start > self.session_open_cap:
            message = (
                f"the first attempt to open a Session may wait {self.session_open_start}s, longer "
                f"than the {self.session_open_cap}s no attempt waits more than"
            )
            raise BoundsError(message)
