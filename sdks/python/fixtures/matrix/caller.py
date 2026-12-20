"""The caller fixture of the Python SDK in the cross-language matrix: one exchange per run, its transcript on
standard output.

`--endpoint <url> --client-id <id> --secret <secret> --exchange <name>`.
"""

from __future__ import annotations

import asyncio
import sys

import ostrel
from acme.orders.v1 import orders_pb2 as pb
from acme.orders.v1.orders_ostrel import FeedClient, NoticesClient, OrdersClient
from matrix.arguments import CallerArguments, UnusableArguments
from matrix.refusal import said_of_call
from matrix.script import (
    ANNOUNCED,
    BROADCAST,
    CALL_TIMEOUT,
    CHANNEL,
    CHATTED,
    END,
    FAILED_PREFIX,
    ORDER_ID,
    QUANTITY,
    REQUEST_RESPONSE,
    REQUEST_STREAM,
    SENT_ITEMS,
    SKU,
    STREAM_REQUEST,
    WATCHED_ITEMS,
)


def _say(line: str) -> None:
    print(line, flush=True)  # noqa: T201


def _sent(status: str) -> pb.OrderEvent:
    return pb.OrderEvent(order_id="up", status=status)


async def _request_response(client: ostrel.Ostrel) -> None:
    answered = await OrdersClient(client).create(
        pb.CreateOrderRequest(order_id=ORDER_ID, sku=SKU, quantity=QUANTITY),
        timeout=CALL_TIMEOUT,
    )
    _say(f"response {answered.order_id}")


async def _request_stream(client: ostrel.Ostrel) -> None:
    watched = FeedClient(client).watch(
        pb.CancelOrderRequest(order_id=str(WATCHED_ITEMS)), timeout=CALL_TIMEOUT
    )
    async with watched as events:
        async for item in events:
            _say(f"item {item.order_id} {item.status}")
    _say(END)


async def _stream_request(client: ostrel.Ostrel) -> None:
    async with FeedClient(client).sync(timeout=CALL_TIMEOUT) as items:
        for number in range(SENT_ITEMS):
            await items.send(_sent(str(number)))
        await items.close()
        digest = await items.result()
    _say(f"digest {digest.events}")


async def _channel(client: ostrel.Ostrel) -> None:
    async with FeedClient(client).chat(timeout=CALL_TIMEOUT) as items:
        for status in CHATTED:
            await items.send(_sent(status))
        await items.close()
        async for answer in items:
            _say(f"item {answer.order_id} {answer.status}")
    _say(END)


async def _broadcast(client: ostrel.Ostrel) -> None:
    branches = await NoticesClient(client).announce_branches(
        pb.Total(value=ANNOUNCED), timeout=CALL_TIMEOUT
    )
    answered: list[tuple[str, int]] = []
    async for branch in branches:
        answered.append((branch.group, branch.result().value))
    for group, value in sorted(answered):
        _say(f"branch {group} {value}")
    _say(END)


EXCHANGES = {
    REQUEST_RESPONSE: _request_response,
    REQUEST_STREAM: _request_stream,
    STREAM_REQUEST: _stream_request,
    CHANNEL: _channel,
    BROADCAST: _broadcast,
}


async def _call(arguments: CallerArguments) -> None:
    config = ostrel.Config.new(
        ostrel.Endpoint.parse(arguments.endpoint),
        ostrel.ClientSecretCredentials(
            ostrel.ClientId.parse(arguments.client_id),
            ostrel.ClientSecret(arguments.secret),
        ),
    )
    async with await ostrel.Ostrel.connect(config) as client:
        await EXCHANGES[arguments.exchange](client)


def main() -> int:
    try:
        arguments = CallerArguments.parse(sys.argv[1:])
    except UnusableArguments as unusable:
        print(unusable, file=sys.stderr, flush=True)  # noqa: T201
        return 1
    try:
        asyncio.run(_call(arguments))
    except Exception as failure:  # noqa: BLE001
        _say(f"{FAILED_PREFIX}{said_of_call(failure)}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
