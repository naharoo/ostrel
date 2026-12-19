"""Streaming ops over the messages of the gateway protocol, and the frames of a streaming call."""

from __future__ import annotations

import asyncio
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, Protocol

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.ops import ChannelOp, RequestStreamOp, StreamRequestOp
from support import gateway as g
from support.aio import bounded
from support.ops import HASH, CreateError, OutOfStockError

if TYPE_CHECKING:
    from support.gateway import GatewayNode, Invocation
    from support.wired import Wired

REQUEST = pb.Item(payload=b"watch")


def _plain(op_id: str) -> dict[str, Any]:
    return {
        "id": op_id,
        "content_hash": HASH,
        "request_type_name": "acme.orders.v1.OrderEvent",
        "request": pb.Item,
        "response": pb.Item,
        "errors": (OutOfStockError,),
    }


def watch_op(**fields: Any) -> RequestStreamOp[pb.Item, pb.Item, CreateError]:  # noqa: ANN401
    return RequestStreamOp[pb.Item, pb.Item, CreateError](
        **{**_plain("acme.orders.v1.Feed/Watch"), **fields}
    )


def upload_op(**fields: Any) -> StreamRequestOp[pb.Item, pb.Item, CreateError]:  # noqa: ANN401
    return StreamRequestOp[pb.Item, pb.Item, CreateError](
        **{**_plain("acme.orders.v1.Feed/Sync"), **fields}
    )


def chat_op(**fields: Any) -> ChannelOp[pb.Item, pb.Item, CreateError]:  # noqa: ANN401
    return ChannelOp[pb.Item, pb.Item, CreateError](
        **{**_plain("acme.orders.v1.Feed/Chat"), **fields}
    )


def wire(payload: bytes = b"", seq: int = 0) -> bytes:
    """A message of the ops above, as an item carries it."""
    return pb.Item(payload=payload, seq=seq).SerializeToString()


def granting(items: int = 0, nbytes: int = 0, call: str = g.CALL) -> pb.InvokeServerFrame:
    """The accepted call of a stream the caller may send `items` and `nbytes` on."""
    frame = g.accepted(call)
    frame.accepted.up_credits = items
    frame.accepted.up_credit_bytes = nbytes
    return frame


def item(payload: bytes = b"", seq: int = 1) -> pb.InvokeServerFrame:
    return pb.InvokeServerFrame(item=pb.Item(seq=seq, payload=wire(payload)))


def raw_item(payload: bytes, seq: int = 1) -> pb.InvokeServerFrame:
    """An item whose payload is no message of the op."""
    return pb.InvokeServerFrame(item=pb.Item(seq=seq, payload=payload))


def granted(items: int = 0, nbytes: int = 0) -> pb.InvokeServerFrame:
    return pb.InvokeServerFrame(credits=pb.Credits(items=items, bytes=nbytes))


def declared(type_name: str = OutOfStockError.type_name) -> pb.InvokeServerFrame:
    error = pb.AppError(
        type=type_name, payload=pb.Progress(percent=3).SerializeToString(), retryable=True
    )
    return g.final(pb.APP_ERROR, app_error=error)


def sent_item(seq: int, payload: bytes = b"") -> pb.InvokeClientFrame:
    return pb.InvokeClientFrame(item=pb.Item(seq=seq, payload=wire(payload)))


def sent_credits(items: int, nbytes: int) -> pb.InvokeClientFrame:
    return pb.InvokeClientFrame(credits=pb.Credits(items=items, bytes=nbytes))


def sent_half_close(seq: int) -> pb.InvokeClientFrame:
    return pb.InvokeClientFrame(half_close=pb.HalfClose(seq=seq))


def sent_cancel(reason: str) -> pb.InvokeClientFrame:
    return pb.InvokeClientFrame(cancel=pb.CancelCall(reason=reason))


async def written(invocation: Invocation) -> pb.InvokeClientFrame:
    """The next frame the caller wrote on the stream of the call, after its header."""
    data = await invocation.stream.message()
    return pb.InvokeClientFrame.FromString(data)


class _Opens(Protocol):
    async def open(self) -> str: ...


@dataclass
class Open:
    """A stream the peer accepted: the node it opened on and the Invoke the node answers."""

    node: GatewayNode
    invocation: Invocation


async def opened(
    stream: _Opens,
    wired: Wired,
    accepting: pb.InvokeServerFrame | None = None,
    *,
    on: GatewayNode | None = None,
) -> Open:
    """Opens `stream`, which the peer of `wired` accepts with `accepting`. A second stream of a
    test is opened `on` the node of the first, which the client reuses."""
    opening = asyncio.ensure_future(stream.open())
    node = on or await wired.node()
    invocation = await node.invoke()
    invocation.respond()
    invocation.send(accepting or g.accepted())
    await bounded("the stream to open", opening)
    return Open(node, invocation)
