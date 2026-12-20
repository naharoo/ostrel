"""The responder fixture of the Python SDK in the cross-language matrix: the five ops of the example
contract, answered as the matrix scripts them, each answer carrying this SDK's name.

`--endpoint <url> --client-id <id> --secret <secret> --group <name>`. It prints
`ready` once the node holds every registration, or `not ready: <reason>`, and
nothing else; it drains and exits on `SIGTERM`.
"""

# Every handler of this fixture answers from the request alone: the matrix
# varies what is called and by whom, never what a handler reads of its Ctx.
# ruff: noqa: ARG002

from __future__ import annotations

import asyncio
import signal
import sys
from typing import TYPE_CHECKING

from acme.orders.v1 import orders_pb2 as pb
from acme.orders.v1.orders_ostrel import (
    Feed,
    FeedHandler,
    Notices,
    NoticesHandler,
    Orders,
    OrdersHandler,
    feed_handlers,
    notices_handlers,
    orders_handlers,
)

import ostrel
from matrix.arguments import ResponderArguments, UnusableArgumentsError
from matrix.refusal import said_of_serving
from matrix.script import CAPACITY, DRAIN_TIMEOUT, NOT_READY_PREFIX, READY

if TYPE_CHECKING:
    from ostrel import Ctx, Incoming, Sender

UNSERVED = (
    "the matrix fixture serves only Orders/Create, Feed/Watch, Feed/Sync, "
    "Feed/Chat and Notices/Announce"
)


def _event(status: str) -> pb.OrderEvent:
    """An item of the matrix: its order id is the name of the SDK that wrote it."""
    return pb.OrderEvent(order_id=ostrel.SDK_NAME, status=status)


def _unserved() -> ostrel.UndeclaredError:
    return ostrel.UndeclaredError(UNSERVED)


class Matrix(OrdersHandler, NoticesHandler, FeedHandler):
    """The responder of the matrix: every answer carries the name of the SDK that wrote it."""

    async def create(self, ctx: Ctx, request: pb.CreateOrderRequest) -> pb.CreateOrderResponse:
        return pb.CreateOrderResponse(order_id=f"{request.order_id}@{ostrel.SDK_NAME}")

    async def amend(self, ctx: Ctx, request: pb.CreateOrderRequest) -> pb.CreateOrderResponse:
        raise _unserved()

    async def restock(self, ctx: Ctx, request: pb.CreateOrderRequest) -> pb.CreateOrderResponse:
        raise _unserved()

    async def cancel(self, ctx: Ctx, request: pb.CancelOrderRequest) -> pb.Acknowledgement:
        raise _unserved()

    async def reserve(self, ctx: Ctx, request: pb.ReserveRequest) -> pb.Acknowledgement:
        raise _unserved()

    async def track(self, ctx: Ctx, request: pb.TrackRequest) -> pb.Acknowledgement:
        raise _unserved()

    async def move(self, ctx: Ctx, request: pb.CancelOrderRequest) -> pb.Acknowledgement:
        raise _unserved()

    async def announce(self, ctx: Ctx, request: pb.Total) -> pb.Total:
        return pb.Total(value=request.value + 1)

    async def confirm(self, ctx: Ctx, request: pb.Total) -> pb.Total:
        raise _unserved()

    async def watch(
        self, ctx: Ctx, request: pb.CancelOrderRequest, out: Sender[pb.OrderEvent]
    ) -> None:
        try:
            count = int(request.order_id)
        except ValueError as unparsable:
            raise _unserved() from unparsable
        for index in range(count):
            await out.send(_event(str(index)))

    async def sync(self, ctx: Ctx, items: Incoming[pb.OrderEvent]) -> pb.Digest:
        events = 0
        while await items.next() is not None:
            events += 1
        return pb.Digest(events=events)

    async def chat(
        self, ctx: Ctx, items: Incoming[pb.OrderEvent], out: Sender[pb.OrderEvent]
    ) -> None:
        while (item := await items.next()) is not None:
            await out.send(_event(item.status.upper()))


def _say(line: str) -> None:
    print(line, flush=True)  # noqa: T201


async def _serve(arguments: ResponderArguments) -> None:
    config = ostrel.Config.new(
        ostrel.Endpoint.parse(arguments.endpoint),
        ostrel.ClientSecretCredentials(
            ostrel.ClientId.parse(arguments.client_id),
            ostrel.ClientSecret(arguments.secret),
        ),
    )
    handled = Matrix()
    handlers = orders_handlers(handled).and_(notices_handlers(handled)).and_(feed_handlers(handled))
    async with await ostrel.Ostrel.connect(config) as client:
        serving = (
            client.serve(handlers)
            .only(
                [
                    Orders.CREATE,
                    Notices.ANNOUNCE,
                    Feed.WATCH,
                    Feed.SYNC,
                    Feed.CHAT,
                ]
            )
            .group(arguments.group)
            .capacity(CAPACITY)
            .drain_timeout(DRAIN_TIMEOUT)
        )
        ready = serving.ready()
        loop = asyncio.get_running_loop()
        stopping: asyncio.Future[None] = loop.create_future()

        def stop() -> None:
            """A second `SIGTERM` while the responder drains asks for nothing more."""
            if not stopping.done():
                stopping.set_result(None)

        loop.add_signal_handler(signal.SIGTERM, stop)
        announcing = asyncio.ensure_future(_announce(ready))
        try:
            await serving.run_until(stopping)
        finally:
            await announcing


async def _announce(ready: ostrel.Ready) -> None:
    try:
        await ready.wait()
    except Exception as not_ready:
        _say(f"{NOT_READY_PREFIX}{said_of_serving(not_ready)}")
    else:
        _say(READY)


def main() -> int:
    try:
        arguments = ResponderArguments.parse(sys.argv[1:])
    except UnusableArgumentsError as unusable:
        print(unusable, file=sys.stderr, flush=True)  # noqa: T201
        return 1
    try:
        asyncio.run(_serve(arguments))
    except Exception as failure:
        print(said_of_serving(failure), file=sys.stderr, flush=True)  # noqa: T201
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
