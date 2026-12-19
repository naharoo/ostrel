"""The generated messages of the gateway protocol are those of the proto the repository holds."""

from __future__ import annotations

import hashlib
from pathlib import Path

from ostrel.gateway.v1 import gateway_pb2

PROJECT = Path(__file__).resolve().parents[1]
PROTO = PROJECT.parents[1] / "proto" / "ostrel" / "gateway" / "v1" / "gateway.proto"


def test_the_wire_module_was_generated_from_the_proto_the_repository_holds() -> None:
    recorded = (PROJECT / "wire.sha256").read_text(encoding="utf-8").strip()
    assert hashlib.sha256(PROTO.read_bytes()).hexdigest() == recorded, (
        "gateway.proto changed: run scripts/generate-wire.sh with protoc 28.3 and commit the result"
    )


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
