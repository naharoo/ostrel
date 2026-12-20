"""What a responder is made of: the handlers it serves, the Session it keeps and how it ends.

The names a program uses are in `ostrel`. The kinds of `ostrel.Cancelled` a handler tells apart
are here.
"""

from ostrel.responder.cancelled import (
    Cancelled,
    DeadlinePassed,
    DrainTimeout,
    Gone,
    Requested,
    SessionLost,
    StreamEnded,
)

__all__ = [
    "Cancelled",
    "DeadlinePassed",
    "DrainTimeout",
    "Gone",
    "Requested",
    "SessionLost",
    "StreamEnded",
]
