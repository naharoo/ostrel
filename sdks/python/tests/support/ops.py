"""Ops over the messages of the gateway protocol, which stand in for the messages of a contract."""

from __future__ import annotations

from typing import Any

from ostrel.ops import Declared, DeclaredError, KeyField, UnaryOp

from ostrel.gateway.v1 import gateway_pb2 as pb

OP = "acme.orders.v1.Orders/Create"
HASH = "sha256:" + "ab" * 32


class CreateError(DeclaredError):
    """The errors the op declares."""


class OutOfStockError(CreateError, Declared[pb.Progress]):
    type_name = "acme.orders.v1.OutOfStock"
    message_type = pb.Progress


def item_is_empty(request: pb.Item) -> bool:
    return request.payload == b""


def op_of(**fields: Any) -> UnaryOp[pb.Item, pb.Item, CreateError]:  # noqa: ANN401
    """A unary op over `Item`s, with the fields given on top of the plain ones."""
    plain: dict[str, Any] = {
        "id": OP,
        "content_hash": HASH,
        "request_type_name": "acme.orders.v1.CreateRequest",
        "request": pb.Item,
        "response": pb.Item,
        "errors": (OutOfStockError,),
    }
    return UnaryOp[pb.Item, pb.Item, CreateError](**{**plain, **fields})


def keyed_by_request(**fields: Any) -> UnaryOp[pb.Item, pb.Item, CreateError]:  # noqa: ANN401
    return op_of(
        at_least_once=True,
        keying="request",
        key_field=KeyField(path="payload", is_empty=item_is_empty),
        **fields,
    )
