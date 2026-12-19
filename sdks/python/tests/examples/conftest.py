"""What the example tests share: a node per test, and the stub of the example contract."""

from __future__ import annotations

import importlib
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import TYPE_CHECKING

import pytest

from ostrel.testkit import docker_reachable, skip_reason, start_node

if TYPE_CHECKING:
    from collections.abc import Iterator
    from types import ModuleType

    from ostrel.testkit import OstrelNode

REPOSITORY = Path(__file__).resolve().parents[4]
GOLDEN = REPOSITORY / "crates/ostrel-codegen/tests/golden/python/acme/orders/v1/orders_ostrel.py"
CONTRACT = REPOSITORY / "proto/examples/acme/orders/v1/orders.proto"


def pytest_collection_modifyitems(items: list[pytest.Item]) -> None:
    """Marks every example test: the gate deselects them and the example script selects them."""
    for item in items:
        if Path(str(item.fspath)).parent == Path(__file__).parent:
            item.add_marker(pytest.mark.example)


@pytest.fixture
def node() -> Iterator[OstrelNode]:
    """A node no other test touches. Where `CI` is set a node that cannot be started fails the
    test; elsewhere the test is skipped when nothing could start one."""
    reason = skip_reason(os.environ, docker_reachable=docker_reachable())
    if reason is not None:
        pytest.skip(reason)
    with start_node() as started:
        yield started


@pytest.fixture(scope="session")
def orders(tmp_path_factory: pytest.TempPathFactory) -> Iterator[ModuleType]:
    """The golden stub of `acme.orders.v1` imported next to the messages protoc writes for it."""
    root = tmp_path_factory.mktemp("generated")
    subprocess.run(  # noqa: S603
        [
            shutil.which("protoc") or "protoc",
            f"-I{REPOSITORY / 'proto/examples'}",
            f"-I{REPOSITORY / 'proto'}",
            f"--python_out={root}",
            str(CONTRACT),
        ],
        check=True,
    )
    shutil.copy(GOLDEN, root / "acme/orders/v1/orders_ostrel.py")
    sys.path.insert(0, str(root))
    try:
        yield importlib.import_module("acme.orders.v1.orders_ostrel")
    finally:
        sys.path.remove(str(root))
        for name in [name for name in sys.modules if name.startswith("acme.")]:
            del sys.modules[name]
