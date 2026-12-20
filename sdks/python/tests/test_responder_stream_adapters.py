from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.ops import ChannelOp, RequestStreamOp, StreamRequestOp
from ostrel.responder.adapters import (
    channel_handler,
    request_stream_handler,
    stream_request_handler,
)
from ostrel.responder.cancelled import Gone
from ostrel.responder.handled import CancelReported, DeclaredReply, Response, Undeclared
from ostrel.responder.handler_error import HandlerCancelled, UndeclaredError
from ostrel.responder.pattern import StreamKind
from ostrel.responder.stream import IncomingError, IncomingFault, ItemSendError, SendFault
from support.aio import async_test
from support.ctx_kit import made
from support.ops import HASH, OutOfStockError
from support.stream_kit import opened

if TYPE_CHECKING:
    from ostrel.responder.ctx import Ctx
    from ostrel.responder.handlers import Handler
    from ostrel.responder.stream import Incoming, Sender

WATCH = "acme.orders.v1.Feed/Watch"
SYNC = "acme.orders.v1.Feed/Sync"
CHAT = "acme.orders.v1.Feed/Chat"


def plain(op_id: str) -> dict[str, object]:
    return {
        "id": op_id,
        "content_hash": HASH,
        "request_type_name": "acme.orders.v1.Item",
        "request": pb.Item,
        "response": pb.Item,
        "errors": (OutOfStockError,),
    }


def encoded(payload: bytes) -> bytes:
    return pb.Item(payload=payload).SerializeToString()


@async_test
async def test_a_request_stream_handler_serves_its_op_and_writes_what_it_is_asked_to() -> None:
    async def method(_ctx: Ctx, request: pb.Item, out: Sender[pb.Item]) -> None:
        await out.send(pb.Item(payload=request.payload + b"!"))

    handler = request_stream_handler(RequestStreamOp(**plain(WATCH)), method)  # type: ignore[arg-type]
    ends = opened(StreamKind.REQUEST_STREAM, None, 1, 100)

    handled = await handler.run(made()[0], encoded(b"hi"), ends.incoming(), ends.sender())

    assert (handler.op, handler.stream_kind) == (WATCH, StreamKind.REQUEST_STREAM)
    assert handled == Response(b"")
    assert [frame.payload for frame in ends.port.take_outbound(10)] == [  # type: ignore[union-attr]
        encoded(b"hi!")
    ]


@async_test
async def test_a_request_that_does_not_decode_is_an_error_the_op_does_not_declare() -> None:
    async def method(_ctx: Ctx, _request: pb.Item, _out: Sender[pb.Item]) -> None:
        raise AssertionError

    handler = request_stream_handler(RequestStreamOp(**plain(WATCH)), method)  # type: ignore[arg-type]
    ends = opened(StreamKind.REQUEST_STREAM, None, 1, 100)

    handled = await handler.run(made()[0], b"\xff\xff\xff", ends.incoming(), ends.sender())

    assert isinstance(handled, Undeclared)
    assert handled.description.startswith("the request does not decode: ")


@async_test
async def test_a_stream_request_handler_reads_decoded_items_and_answers_one_response() -> None:
    async def method(_ctx: Ctx, items: Incoming[pb.Item]) -> pb.Item:
        joined = b",".join([item.payload async for item in items])
        return pb.Item(payload=joined)

    handler = stream_request_handler(StreamRequestOp(**plain(SYNC)), method)  # type: ignore[arg-type]
    ends = opened(StreamKind.STREAM_REQUEST, encoded(b"a"), 0, 0)
    ends.port.item(2, encoded(b"b"))
    ends.port.half_close(3)

    handled = await handler.run(made()[0], b"", ends.incoming(), ends.sender())

    assert handler.stream_kind is StreamKind.STREAM_REQUEST
    assert handled == Response(encoded(b"a,b"))


@async_test
async def test_a_channel_handler_reads_and_writes_decoded_items() -> None:
    async def method(_ctx: Ctx, items: Incoming[pb.Item], out: Sender[pb.Item]) -> None:
        async for item in items:
            await out.send(pb.Item(payload=item.payload.upper()))

    handler = channel_handler(ChannelOp(**plain(CHAT)), method)  # type: ignore[arg-type]
    ends = opened(StreamKind.CHANNEL, encoded(b"a"), 2, 100)
    ends.port.half_close(2)

    handled = await handler.run(made()[0], b"", ends.incoming(), ends.sender())

    assert handler.stream_kind is StreamKind.CHANNEL
    assert handled == Response(b"")
    assert [frame.payload for frame in ends.port.take_outbound(10)[:1]] == [  # type: ignore[union-attr]
        encoded(b"A")
    ]


@async_test
async def test_an_item_that_does_not_decode_is_raised_to_the_handler_at_its_place() -> None:
    async def method(_ctx: Ctx, items: Incoming[pb.Item]) -> pb.Item:
        await items.next()
        return pb.Item()

    handler = stream_request_handler(StreamRequestOp(**plain(SYNC)), method)  # type: ignore[arg-type]
    ends = opened(StreamKind.STREAM_REQUEST, b"\xff\xff\xff", 0, 0)

    handled = await handler.run(made()[0], b"", ends.incoming(), ends.sender())

    assert isinstance(handled, Undeclared)
    assert handled.description.startswith("an item of the caller does not decode: ")


@pytest.mark.parametrize(
    "kind", [StreamKind.REQUEST_STREAM, StreamKind.STREAM_REQUEST, StreamKind.CHANNEL]
)
@async_test
async def test_the_errors_a_streaming_handler_raises_end_as_they_do_for_a_unary_one(
    kind: StreamKind,
) -> None:
    ends = opened(kind, encoded(b"x") if kind is not StreamKind.REQUEST_STREAM else None, 1, 1)

    async def declared(*_args: object) -> pb.Item:
        raise OutOfStockError(pb.Progress(percent=7, message="m"), message="sorry", retryable=True)

    async def undeclared(*_args: object) -> pb.Item:
        raise UndeclaredError(NOTHING)

    async def cancelled(*_args: object) -> pb.Item:
        raise HandlerCancelled

    async def panicked(*_args: object) -> pb.Item:
        raise RuntimeError

    outcomes = []
    for method in (declared, undeclared, cancelled):
        handler = handler_of_kind(kind, method)
        outcomes.append(await handler.run(made()[0], encoded(b"x"), ends.incoming(), ends.sender()))
    assert outcomes == [
        DeclaredReply(
            type_name="acme.orders.v1.OutOfStock",
            payload=pb.Progress(percent=7, message="m").SerializeToString(),
            retryable=True,
            message="sorry",
        ),
        Undeclared(NOTHING),
        CancelReported(),
    ]
    with pytest.raises(RuntimeError):
        await handler_of_kind(kind, panicked).run(
            made()[0], encoded(b"x"), ends.incoming(), ends.sender()
        )


NOTHING = "nothing worked"


def handler_of_kind(kind: StreamKind, method: object) -> Handler:
    if kind is StreamKind.REQUEST_STREAM:
        return request_stream_handler(RequestStreamOp(**plain(WATCH)), method)  # type: ignore[arg-type]
    if kind is StreamKind.STREAM_REQUEST:
        return stream_request_handler(StreamRequestOp(**plain(SYNC)), method)  # type: ignore[arg-type]
    return channel_handler(ChannelOp(**plain(CHAT)), method)  # type: ignore[arg-type]


@pytest.mark.parametrize(
    "error",
    [
        IncomingError(IncomingFault.STOPPED, cancelled=Gone()),
        IncomingError(IncomingFault.OUT_OF_ORDER, expected=1, got=2),
        ItemSendError(SendFault.STOPPED, cancelled=Gone()),
    ],
)
@async_test
async def test_a_stream_error_the_handler_lets_through_is_a_panic_not_an_answer(
    error: Exception,
) -> None:
    ends = opened(StreamKind.CHANNEL, encoded(b"x"), 1, 1)

    async def failing(*_args: object) -> pb.Item:
        raise error

    with pytest.raises(type(error)):
        await handler_of_kind(StreamKind.CHANNEL, failing).run(
            made()[0], b"", ends.incoming(), ends.sender()
        )
