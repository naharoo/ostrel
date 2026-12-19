"""The Python SDK of Ostrel."""

from ostrel._version import SDK_NAME, SDK_VERSION
from ostrel.call import CallOptions
from ostrel.client import Attachment, Ostrel
from ostrel.handle import Branches, CallHandle, Collected
from ostrel.ops import (
    BroadcastOp,
    ChannelOp,
    Declared,
    DeclaredError,
    KeyField,
    Op,
    RequestStreamOp,
    StreamRequestOp,
    UnaryOp,
)
from ostrel.runtime_range import IncompatibleRuntimeError, require_runtime

__all__ = [
    "SDK_NAME",
    "SDK_VERSION",
    "Attachment",
    "Branches",
    "BroadcastOp",
    "CallHandle",
    "CallOptions",
    "ChannelOp",
    "Collected",
    "Declared",
    "DeclaredError",
    "IncompatibleRuntimeError",
    "KeyField",
    "Op",
    "Ostrel",
    "RequestStreamOp",
    "StreamRequestOp",
    "UnaryOp",
    "require_runtime",
]
