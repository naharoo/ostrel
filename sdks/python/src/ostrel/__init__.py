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
from ostrel.streaming import (
    BidiStream,
    CallEnded,
    ClientStream,
    ItemTooLarge,
    SenderClosed,
    SendError,
    ServerStream,
    StreamClosedError,
    StreamNotOpenError,
)

__all__ = [
    "SDK_NAME",
    "SDK_VERSION",
    "Attachment",
    "BidiStream",
    "Branches",
    "BroadcastOp",
    "CallEnded",
    "CallHandle",
    "CallOptions",
    "ChannelOp",
    "ClientStream",
    "Collected",
    "Declared",
    "DeclaredError",
    "IncompatibleRuntimeError",
    "ItemTooLarge",
    "KeyField",
    "Op",
    "Ostrel",
    "RequestStreamOp",
    "SendError",
    "SenderClosed",
    "ServerStream",
    "StreamClosedError",
    "StreamNotOpenError",
    "StreamRequestOp",
    "UnaryOp",
    "require_runtime",
]
