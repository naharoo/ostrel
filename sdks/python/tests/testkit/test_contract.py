"""The contract a descriptor set holds, and the request that pushes it."""

from __future__ import annotations

import base64
import json

import pytest

from ostrel.testkit import (
    AmbiguousPackageError,
    MalformedDescriptorSetError,
    NoServiceError,
    contract_package,
    push_request_body,
)
from support.descriptor_sets import descriptor_set, file_of

ORDERS = descriptor_set(file_of("acme/orders/v1/orders.proto", "acme.orders.v1", "Orders"))


def test_the_package_of_a_contract_is_the_one_of_the_files_that_declare_a_service() -> None:
    imported = file_of("ostrel/options.proto", "ostrel")
    declaring = file_of("acme/orders/v1/orders.proto", "acme.orders.v1", "Orders", "Ledger")

    assert contract_package(descriptor_set(imported, declaring)) == "acme.orders.v1"


def test_several_files_of_one_package_are_one_contract() -> None:
    first = file_of("acme/orders/v1/orders.proto", "acme.orders.v1", "Orders")
    second = file_of("acme/orders/v1/ledger.proto", "acme.orders.v1", "Ledger")

    assert contract_package(descriptor_set(first, second)) == "acme.orders.v1"


def test_a_descriptor_set_that_is_not_one_is_refused_with_what_protobuf_said() -> None:
    with pytest.raises(MalformedDescriptorSetError) as raised:
        contract_package(b"\xff\xff\xff")

    assert str(raised.value).startswith("the descriptor set cannot be read: ")


def test_a_descriptor_set_that_declares_no_service_is_refused() -> None:
    only_messages = descriptor_set(file_of("acme/orders/v1/orders.proto", "acme.orders.v1"))

    with pytest.raises(NoServiceError) as raised:
        contract_package(only_messages)

    assert str(raised.value) == (
        "the descriptor set declares no service, so it holds no contract to push"
    )


def test_a_descriptor_set_that_declares_services_in_two_packages_is_refused_naming_both() -> None:
    both = descriptor_set(
        file_of("b/b.proto", "acme.zeta.v1", "Zeta"),
        file_of("a/a.proto", "acme.alpha.v1", "Alpha"),
    )

    with pytest.raises(AmbiguousPackageError) as raised:
        contract_package(both)

    assert str(raised.value) == (
        "the descriptor set declares services in two packages, `acme.alpha.v1` and "
        "`acme.zeta.v1`; push one contract at a time or name the package"
    )


def test_the_push_request_carries_the_package_the_descriptor_set_in_base64_and_force() -> None:
    body = json.loads(push_request_body(ORDERS, "acme.orders.v1", force=False))

    assert body == {
        "package": "acme.orders.v1",
        "descriptor_set": base64.b64encode(ORDERS).decode("ascii"),
        "force": False,
    }


def test_the_push_request_can_force() -> None:
    body = json.loads(push_request_body(ORDERS, "acme.orders.v1", force=True))

    assert body["force"] is True
