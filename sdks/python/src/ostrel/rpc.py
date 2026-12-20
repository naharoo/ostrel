"""An rpc of the gateway over a connection, and how it fails, said as the Rust SDK says it."""

from __future__ import annotations

from typing import TYPE_CHECKING, TypeVar

from google.protobuf.message import DecodeError, Message

from ostrel.outcome import RpcCode
from ostrel.transport import MessageTooLarge, NeverWritten, TransportError

if TYPE_CHECKING:
    from collections.abc import Mapping

    from ostrel.transport import CallStream, Connection, Status

M = TypeVar("M", bound=Message)


class RpcError(Exception):
    """An rpc that failed: the status it ended with, and what is known of whether it was written."""

    def __init__(
        self,
        code: RpcCode,
        message: str,
        *,
        never_written: bool = False,
        from_transport: bool = False,
    ) -> None:
        super().__init__(f"{code.name}: {message}")
        self.code = code
        self.message = message
        self.never_written = never_written
        """Whether the rpc is proven never to have been processed, so that it may be sent again."""
        self.from_transport = from_transport
        """Whether the connection failed, which the SDK says as `UNAVAILABLE` whatever the cause."""


def _of_transport(error: TransportError) -> RpcError:
    if isinstance(error, MessageTooLarge):
        return RpcError(RpcCode.OUT_OF_RANGE, str(error))
    return RpcError(
        RpcCode.UNAVAILABLE,
        str(error),
        never_written=isinstance(error, NeverWritten),
        from_transport=True,
    )


def _of_status(status: Status) -> RpcError:
    return RpcError(RpcCode.from_wire(status.code), status.message)


def _decoded(kind: type[M], data: bytes) -> M:
    try:
        return kind.FromString(data)
    except DecodeError as error:
        message = f"failed to decode Protobuf message: {error}"
        raise RpcError(RpcCode.INTERNAL, message) from error


async def _opened(
    connection: Connection,
    path: str,
    first: Message,
    metadata: Mapping[str, str],
    *,
    last: bool,
) -> CallStream:
    """Opens `path`, writes `first` and returns once the response headers are there."""
    try:
        stream = await connection.open_stream(path, metadata=metadata)
    except TransportError as error:
        raise _of_transport(error) from error
    try:
        await stream.write(first.SerializeToString(), last=last)
        await stream.until_response()
    except TransportError as error:
        raise _of_transport(error) from error
    except BaseException:
        stream.cancel()
        raise
    return stream


async def open_call(
    connection: Connection,
    path: str,
    first: Message,
    metadata: Mapping[str, str],
) -> CallStream:
    """Opens `path`, writes `first`, and returns once the response headers are there.

    The write side stays open. A call that ended with a status before any message came is that
    status, as an `RpcError`; a message that came with it is read first.
    """
    stream = await _opened(connection, path, first, metadata, last=False)
    if (
        stream.status is not None
        and stream.status.code != RpcCode.OK.value
        and not stream.has_unread
    ):
        raise _of_status(stream.status)
    return stream


async def read_frame(stream: CallStream, kind: type[M]) -> M | None:
    """The next message of `stream` as a `kind`, or None once the call ended with a status."""
    try:
        data = await stream.read()
    except TransportError as error:
        raise _of_transport(error) from error
    return None if data is None else _decoded(kind, data)


async def unary_call(
    connection: Connection,
    path: str,
    request: Message,
    reply: type[M],
    metadata: Mapping[str, str],
) -> M:
    """The one message of `reply` that `path` answers to `request`."""
    stream = await _opened(connection, path, request, metadata, last=True)
    answer = await read_frame(stream, reply)
    second = None if answer is None else await read_frame(stream, reply)
    assert stream.status is not None  # noqa: S101
    if stream.status.code != RpcCode.OK.value:
        raise _of_status(stream.status)
    if answer is None:
        message = "the call answered no message"
        raise RpcError(RpcCode.INTERNAL, message)
    if second is not None:
        message = "the call answered more than one message"
        raise RpcError(RpcCode.INTERNAL, message)
    return answer
