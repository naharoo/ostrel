"""Handlers of an example contract, for tests that never run them."""

from __future__ import annotations

from ostrel.responder.handlers import Handler, Handlers

from ostrel.responder.handled import Response

HASH = "sha256:" + "ab" * 32
OTHER_HASH = "sha256:" + "cd" * 32
DESCRIPTOR = b"descriptor-set"
CREATE = "acme.orders.v1.Orders/Create"
CANCEL = "acme.orders.v1.Orders/Cancel"
QUOTE = "acme.quotes.v1.Quotes/Price"


async def echo(_ctx: object, payload: bytes) -> Response:
    return Response(payload)


def unary(op: str) -> Handler:
    return Handler.unary(op, echo)


def handlers(*ops: str, content_hash: str = HASH) -> Handlers:
    return Handlers(
        content_hash=content_hash,
        descriptor_set=DESCRIPTOR,
        entries=[unary(op) for op in ops] or [unary(CREATE)],
    )
