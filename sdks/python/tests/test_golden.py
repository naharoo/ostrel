"""The stub the code generator writes for the example contract loads against this runtime."""

from __future__ import annotations

import importlib
import shutil
import subprocess
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest

import ostrel

if TYPE_CHECKING:
    from collections.abc import Iterator
    from types import ModuleType

REPOSITORY = Path(__file__).resolve().parents[3]
GOLDEN = REPOSITORY / "crates/ostrel-codegen/tests/golden/python/acme/orders/v1/orders_ostrel.py"
CONTRACT = REPOSITORY / "proto/examples/acme/orders/v1/orders.proto"


@pytest.fixture(scope="module")
def orders(tmp_path_factory: pytest.TempPathFactory) -> Iterator[ModuleType]:
    """The golden stub imported next to the `orders_pb2` protoc writes for the contract."""
    root = tmp_path_factory.mktemp("generated")
    subprocess.run(  # noqa: S603
        [
            "protoc",
            f"-I{REPOSITORY / 'proto/examples'}",
            f"-I{REPOSITORY / 'proto'}",
            f"--python_out={root}",
            str(CONTRACT),
        ],
        check=True,
    )
    target = root / "acme/orders/v1"
    shutil.copy(GOLDEN, target / "orders_ostrel.py")
    sys.path.insert(0, str(root))
    try:
        yield importlib.import_module("acme.orders.v1.orders_ostrel")
    finally:
        sys.path.remove(str(root))
        for name in [name for name in sys.modules if name.startswith("acme.")]:
            del sys.modules[name]


def test_the_golden_stub_imports_against_the_runtime(orders: ModuleType) -> None:
    assert orders.REQUIRED_RUNTIME == "^0.1.0"
    assert ostrel.SDK_VERSION == "0.1.0"


def test_each_pattern_of_exchange_is_the_op_class_the_stub_declares(orders: ModuleType) -> None:
    kinds = {
        "_orders_create_op": ostrel.UnaryOp,
        "_notices_announce_op": ostrel.BroadcastOp,
        "_feed_watch_op": ostrel.RequestStreamOp,
        "_feed_sync_op": ostrel.StreamRequestOp,
        "_feed_chat_op": ostrel.ChannelOp,
    }
    for name, kind in kinds.items():
        assert type(getattr(orders, name)) is kind, name


def test_the_policy_the_contract_gives_an_op_is_what_the_stub_declares(orders: ModuleType) -> None:
    amend: Any = orders._orders_amend_op  # noqa: SLF001
    assert (amend.at_least_once, amend.keying) == (True, "request")
    assert amend.key_field.path == "order_id"
    post: Any = orders._ledger_post_op  # noqa: SLF001
    assert (post.at_least_once, post.keying, post.key_field) == (True, "generated", None)
    assert orders._quotes_create_op.targets_group is True  # noqa: SLF001


def test_a_declared_error_of_the_stub_carries_its_message_and_is_caught_by_its_op(
    orders: ModuleType,
) -> None:
    error = orders.OrdersCreateInsufficientStock(
        orders._pb0.InsufficientStock(sku="s", available=2),  # noqa: SLF001
        message="out",
    )
    assert isinstance(error, orders.OrdersCreateError)
    assert isinstance(error, ostrel.DeclaredError)
    assert (error.payload.sku, error.payload.available, str(error)) == ("s", 2, "out")


def test_a_key_that_is_empty_in_the_request_is_said_so_by_the_stub(orders: ModuleType) -> None:
    pb = orders._pb0  # noqa: SLF001
    key_is_empty = orders._orders_amend_op.key_field.is_empty  # noqa: SLF001
    assert key_is_empty(pb.CreateOrderRequest()) is True
    assert key_is_empty(pb.CreateOrderRequest(order_id="o")) is False
    nested = orders._ledger_close_op.key_field.is_empty  # noqa: SLF001
    assert nested(pb.Batch()) is True
    assert nested(pb.Batch(entry=pb.Entry(counter=pb.Counter()))) is True
    assert nested(pb.Batch(entry=pb.Entry(counter=pb.Counter(sequence=0)))) is False
