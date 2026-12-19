"""The example tests of the kit: a caller of the generated `Orders` client against a real node.

Each test starts a node of its own, from `OSTREL_BIN`, `OSTREL_IMAGE` or the released image. A test
that needs a Responder waits for the responder side of the SDK; the kit gives it the node's
`config()`, which is what that side is configured with, and `push`, which is what it registers
against.
"""

from __future__ import annotations

import importlib
import json
from typing import TYPE_CHECKING

import pytest

from ostrel.gateway_rpcs import RpcFailed
from ostrel.outcome import CallFailed, Executed, OutcomeCode, RejectReason, RpcCode
from support.aio import async_test, bounded

if TYPE_CHECKING:
    from types import ModuleType

    from ostrel.testkit import OstrelNode

UNKNOWN_CALL = "c_0192e0a0-7b3c-7000-8000-000000000001"


def messages(orders: ModuleType) -> ModuleType:
    assert orders.__name__ == "acme.orders.v1.orders_ostrel"
    return importlib.import_module("acme.orders.v1.orders_pb2")


def test_a_node_takes_the_contract_of_a_stub_and_takes_it_again_unchanged(
    node: OstrelNode, orders: ModuleType
) -> None:
    first = node.push(orders.DESCRIPTOR_SET)
    again = node.push(orders.DESCRIPTOR_SET)

    assert first.package == "acme.orders.v1"
    assert json.loads(first.answer) == {
        "ok": True,
        "revision": 1,
        "content_hash": orders.CONTENT_HASH,
        "errors": [],
        "warnings": [],
        "diff_summary": "first revision",
    }
    assert json.loads(again.answer) == {
        "ok": True,
        "revision": 1,
        "content_hash": orders.CONTENT_HASH,
        "errors": [],
        "warnings": [],
        "diff_summary": "compatible with revision 1",
    }


@async_test
async def test_a_call_to_an_op_whose_contract_was_never_pushed_is_rejected_not_found(
    node: OstrelNode, orders: ModuleType
) -> None:
    request = messages(orders).CreateOrderRequest(order_id="o-1", sku="sku", quantity=1)

    async with await node.connect() as client:
        with pytest.raises(CallFailed) as raised:
            await bounded("the call", orders.OrdersClient(client).create(request))

    failed = raised.value
    assert (failed.code, failed.reject_reason, failed.executed) == (
        OutcomeCode.REJECTED,
        RejectReason.NOT_FOUND,
        Executed.NO,
    )
    assert failed.detail == "unknown op"


@async_test
async def test_a_call_to_a_pushed_op_with_no_responder_ends_no_responders_and_not_executed(
    node: OstrelNode, orders: ModuleType
) -> None:
    node.push(orders.DESCRIPTOR_SET)
    request = messages(orders).CreateOrderRequest(order_id="o-1", sku="sku", quantity=1)

    async with await node.connect() as client:
        with pytest.raises(CallFailed) as raised:
            await bounded("the call", orders.OrdersClient(client).create(request))

    failed = raised.value
    assert (failed.code, failed.executed) == (OutcomeCode.NO_RESPONDERS, Executed.NO)


@async_test
async def test_a_request_the_contract_cannot_key_is_refused_before_it_is_sent(
    node: OstrelNode, orders: ModuleType
) -> None:
    node.push(orders.DESCRIPTOR_SET)
    request = messages(orders).CreateOrderRequest(order_id="", sku="sku", quantity=1)

    async with await node.connect() as client:
        with pytest.raises(CallFailed) as raised:
            await bounded("the call", orders.OrdersClient(client).create(request))

    failed = raised.value
    assert (failed.code, failed.reject_reason, failed.executed) == (
        OutcomeCode.REJECTED,
        RejectReason.INVALID_ARGUMENT,
        Executed.NO,
    )
    assert failed.detail == (
        "the sdk refused the request before sending it: the idempotency key field `order_id` "
        "of `acme.orders.v1.Orders/Create` is empty"
    )


@async_test
async def test_the_status_of_a_call_the_node_never_saw_is_not_found(node: OstrelNode) -> None:
    async with await node.connect() as client:
        with pytest.raises(RpcFailed) as raised:
            await bounded("the status", client.call_status(UNKNOWN_CALL))

    assert raised.value.refusal == (RpcCode.NOT_FOUND, "unknown call")


@async_test
async def test_a_cancel_of_a_call_the_node_never_saw_is_not_found(node: OstrelNode) -> None:
    async with await node.connect() as client:
        with pytest.raises(RpcFailed) as raised:
            await bounded("the cancel", client.cancel(UNKNOWN_CALL, "no longer needed"))

    assert raised.value.refusal == (RpcCode.NOT_FOUND, "unknown call")


@async_test
async def test_a_client_that_names_its_id_is_let_in_with_any_secret(node: OstrelNode) -> None:
    async with await node.connect("billing-worker") as client:
        with pytest.raises(RpcFailed) as raised:
            await bounded("the status", client.call_status(UNKNOWN_CALL))

    assert raised.value.refusal == (RpcCode.NOT_FOUND, "unknown call")
