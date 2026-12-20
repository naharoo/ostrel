"""What the matrix sends and what it expects back, which is the same table in every language."""

from __future__ import annotations

from typing import Final

ORDER_ID: Final = "matrix-1"
SKU: Final = "matrix-sku"
QUANTITY: Final = 1
WATCHED_ITEMS: Final = 3
SENT_ITEMS: Final = 3
CHATTED: Final = ("a", "b")
ANNOUNCED: Final = 7

REQUEST_RESPONSE: Final = "request-response"
REQUEST_STREAM: Final = "request-stream"
STREAM_REQUEST: Final = "stream-request"
CHANNEL: Final = "channel"
BROADCAST: Final = "broadcast"

EXCHANGES: Final = (REQUEST_RESPONSE, REQUEST_STREAM, STREAM_REQUEST, CHANNEL, BROADCAST)

READY: Final = "ready"
NOT_READY_PREFIX: Final = "not ready: "
FAILED_PREFIX: Final = "failed: "
END: Final = "end"

#: How long the responder drains for when it is told to stop.
DRAIN_TIMEOUT: Final = 3.0

#: How many attempts a registration of the matrix takes at once.
CAPACITY: Final = 4

#: The timeout of every call, past the matrix's own bound: a cell fails by its
#: transcript, never by a bound of the fixture's own.
CALL_TIMEOUT: Final = 600.0
