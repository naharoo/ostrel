"""The generated messages of the gateway protocol are those of the proto the repository holds."""

from __future__ import annotations

import hashlib
import importlib
from pathlib import Path

import pytest

from ostrel.gateway.v1 import gateway_pb2

PROJECT = Path(__file__).resolve().parents[1]
PROTOS = PROJECT.parents[1] / "proto"


def recorded() -> dict[str, str]:
    lines = (PROJECT / "wire.sha256").read_text(encoding="utf-8").splitlines()
    return {path: digest for digest, path in (line.split("  ", 1) for line in lines)}


@pytest.mark.parametrize("proto", ["ostrel/gateway/v1/gateway.proto", "ostrel/options.proto"])
def test_the_wire_modules_were_generated_from_the_protos_the_repository_holds(proto: str) -> None:
    digest = hashlib.sha256((PROTOS / proto).read_bytes()).hexdigest()
    assert recorded()[proto] == digest, (
        f"{proto} changed: run scripts/generate-wire.sh with protoc 28.3 and commit the result"
    )


def test_the_options_every_contract_imports_are_shipped_with_the_runtime() -> None:
    options = importlib.import_module("ostrel.options_pb2")
    assert options.DESCRIPTOR.name == "ostrel/options.proto"
    assert options.DESCRIPTOR.package == "ostrel"


def test_a_hello_survives_the_wire() -> None:
    hello = gateway_pb2.Hello(
        sdk="ostrel-python",
        sdk_version="0.1.0",
        protocol="ostrel.gateway.v1",
        capabilities=["drain_ack", "progress", "resume", "streams"],
    )
    again = gateway_pb2.Hello.FromString(hello.SerializeToString())
    assert again == hello
    assert list(again.capabilities) == ["drain_ack", "progress", "resume", "streams"]


def test_the_identity_keeps_the_typed_attributes_the_proto_gives_it() -> None:
    identity = gateway_pb2.Identity(id="user-1")
    identity.attributes["limit"].int_value = 2**63 - 1
    again = gateway_pb2.Identity.FromString(identity.SerializeToString())
    assert again.attributes["limit"].int_value == 2**63 - 1
