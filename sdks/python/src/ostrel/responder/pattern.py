"""The exchange patterns of a streaming op, and what an invocation says of its channels."""

from __future__ import annotations

import enum
from dataclasses import dataclass

UNLIMITED_ITEM_BYTES = 2**64 - 1


class StreamKind(enum.Enum):
    """The exchange pattern of a streaming op."""

    REQUEST_STREAM = "request_stream"
    STREAM_REQUEST = "stream_request"
    CHANNEL = "channel"


@dataclass(frozen=True)
class StreamStart:
    """What an invocation of a streaming op tells the responder about its channels."""

    kind: StreamKind
    first_item_carried: bool
    """Whether the call's first item travelled in the invocation, which is then item 1 of `up`."""
    credits: int
    """The grant of `down`, in items."""
    credit_bytes: int
    """The grant of `down`, in bytes."""
    max_item_bytes: int
    """The largest item the handler may send; the op's `max_item_bytes`."""
    max_items: int | None
    """How many items the handler may send in all, none for no limit."""
