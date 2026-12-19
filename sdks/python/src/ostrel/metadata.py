"""What every rpc of the SDK says about itself: its token, the SDK and the features it uses.

The `Hello` of a responder says the same as the metadata of its `Session` rpc, as the node reads both.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import ostrel
from ostrel._wire import gateway_pb2

if TYPE_CHECKING:
    from ostrel.token import AccessToken

PROTOCOL = "ostrel.gateway.v1"
CAPABILITIES = "attach,cancel_by_key,moved,progress"
"""The optional features of the protocol a caller uses on every rpc but a stream."""

STREAM_CAPABILITIES = "streams"
"""What an Invoke that opens a stream says."""

BROADCAST_CAPABILITIES = "attach,broadcast,cancel_by_key,moved,progress"
"""What a handle that follows a Broadcast says."""

RESPONDER_CAPABILITIES = ("drain_ack", "progress", "resume", "streams")
"""What a responder's Session says, in its metadata and in its Hello."""

AUTHORIZATION = "authorization"
SDK = "ostrel-sdk"
SDK_CAPABILITIES = "ostrel-capabilities"
_PRINTABLE = range(0x20, 0x7F)


class TokenNotMetadataError(ValueError):
    """The access token holds bytes no header may carry. It never quotes the token."""

    def __init__(self) -> None:
        super().__init__("the access token is no metadata value")


def identified(token: AccessToken, capabilities: str) -> dict[str, str]:
    """The metadata of one rpc, naming the caller's token, the SDK and the features it uses."""
    secret = token.expose()
    if any(ord(character) not in _PRINTABLE for character in secret):
        raise TokenNotMetadataError
    return {
        AUTHORIZATION: f"Bearer {secret}",
        SDK: f"{ostrel.SDK_NAME}/{ostrel.SDK_VERSION}",
        SDK_CAPABILITIES: capabilities,
    }


def responder_identified(token: AccessToken) -> dict[str, str]:
    """The metadata of a responder's Session rpc."""
    return identified(token, ",".join(RESPONDER_CAPABILITIES))


def hello() -> gateway_pb2.Hello:
    """The first frame of a responder's Session, without the resume of an earlier one."""
    return gateway_pb2.Hello(
        sdk=ostrel.SDK_NAME,
        sdk_version=ostrel.SDK_VERSION,
        protocol=PROTOCOL,
        capabilities=list(RESPONDER_CAPABILITIES),
    )
