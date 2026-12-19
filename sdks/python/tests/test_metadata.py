"""What every rpc of the SDK says about itself, and that its Hello says the same."""

from __future__ import annotations

import tomllib
from pathlib import Path

import pytest

import ostrel
from ostrel.gateway.v1 import gateway_pb2
from ostrel.metadata import (
    BROADCAST_CAPABILITIES,
    CAPABILITIES,
    PROTOCOL,
    RESPONDER_CAPABILITIES,
    STREAM_CAPABILITIES,
    TokenNotMetadataError,
    hello,
    identified,
    responder_identified,
)
from ostrel.token import AccessToken

ROOT = Path(__file__).resolve().parents[3]


def test_the_sdk_version_is_the_version_of_the_workspace_and_of_the_package() -> None:
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    package = tomllib.loads((ROOT / "sdks/python/pyproject.toml").read_text(encoding="utf-8"))
    assert workspace["workspace"]["package"]["version"] == ostrel.SDK_VERSION
    assert package["project"]["version"] == ostrel.SDK_VERSION


def test_a_caller_rpc_carries_the_token_the_sdk_and_the_features_it_uses() -> None:
    assert identified(AccessToken("tok"), CAPABILITIES) == {
        "authorization": "Bearer tok",
        "ostrel-sdk": f"ostrel-python/{ostrel.SDK_VERSION}",
        "ostrel-capabilities": "attach,cancel_by_key,moved,progress",
    }


def test_the_capabilities_of_each_kind_of_rpc_are_the_ones_the_protocol_names() -> None:
    assert CAPABILITIES == "attach,cancel_by_key,moved,progress"
    assert STREAM_CAPABILITIES == "streams"
    assert BROADCAST_CAPABILITIES == "attach,broadcast,cancel_by_key,moved,progress"
    assert RESPONDER_CAPABILITIES == ("drain_ack", "progress", "resume", "streams")


def test_the_session_rpc_and_the_hello_of_a_responder_say_the_same() -> None:
    metadata = responder_identified(AccessToken("tok"))
    message = gateway_pb2.Hello.FromString(hello().SerializeToString())
    assert metadata["ostrel-capabilities"].split(",") == list(message.capabilities)
    assert metadata["ostrel-sdk"] == f"{message.sdk}/{message.sdk_version}"
    assert message.protocol == PROTOCOL == "ostrel.gateway.v1"
    assert message.sdk == "ostrel-python"
    assert not message.HasField("resume")


@pytest.mark.parametrize("token", ["bad\ntoken", "bad\x00token", "tökén", "bad\x7ftoken"])
def test_a_token_no_header_may_carry_is_refused_without_quoting_it(token: str) -> None:
    with pytest.raises(TokenNotMetadataError) as raised:
        identified(AccessToken(token), CAPABILITIES)
    assert token not in str(raised.value)
