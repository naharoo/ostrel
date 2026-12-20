"""HTTP/2 connections the SDK owns, and calls on them that say whether a request was ever written.

The SDK resubmits a request only when it can prove the request was never written, so it cannot use a
transport that reports a refused stream, a failed connect and a lost connection alike. This module
opens its own sockets, never reconnects or retries by itself, and reports a failed request as one of
two things:

* `NeverWritten`: the connection could not be made, the request was never handed to the socket, or
  the peer reset the stream as refused. Nothing of the request was processed.
* `StreamBroken`: the first byte of the request was handed to the socket and the outcome is unknown.
  A reset for any other reason and a lost connection prove nothing and end here. A GOAWAY ends no
  call at all: it only refuses new ones.
"""

from __future__ import annotations

import asyncio
import contextlib
from collections import deque
from dataclasses import dataclass, field
from typing import TYPE_CHECKING
from urllib.parse import unquote

import h2.config
import h2.connection
import h2.errors
import h2.events
import h2.exceptions

from ostrel import waits
from ostrel._frames import GoawayFilter
from ostrel.timing import Elapsed

if TYPE_CHECKING:
    import ssl
    from collections.abc import Awaitable, Callable, Iterable, Mapping

    from ostrel.timing import Time

OK = 0
CANCELLED = 1
UNKNOWN = 2
PERMISSION_DENIED = 7
UNIMPLEMENTED = 12
INTERNAL = 13
UNAVAILABLE = 14
UNAUTHENTICATED = 16

DEFAULT_MAX_MESSAGE = 32 * 1024 * 1024
DEFAULT_CONNECT_TIMEOUT = 10.0

_HTTP_STATUS_CODES = {
    400: INTERNAL,
    401: UNAUTHENTICATED,
    403: PERMISSION_DENIED,
    404: UNIMPLEMENTED,
    429: UNAVAILABLE,
    502: UNAVAILABLE,
    503: UNAVAILABLE,
    504: UNAVAILABLE,
}
_PREFIX_SIZE = 5
_READ_SIZE = 65536


class TransportError(Exception):
    """A call on a connection failed."""


class NeverWritten(TransportError):  # noqa: N818
    """The request is proven never to have been processed by the peer, so it may be sent again."""


class ConnectFailed(NeverWritten):
    """No connection could be made."""


class StreamBroken(TransportError):  # noqa: N818
    """The stream failed once its request was handed to the socket; processed or not is unknown."""


class MessageTooLarge(StreamBroken):
    """The peer announced a message over the limit."""


class StreamCancelled(TransportError):  # noqa: N818
    """The call was cancelled on this side."""


@dataclass(frozen=True)
class Target:
    """Where a node listens, and how to speak to it."""

    host: str
    port: int
    tls: ssl.SSLContext | None = None
    server_name: str | None = None

    @property
    def authority(self) -> str:
        return f"{self.host}:{self.port}"


@dataclass(frozen=True)
class Status:
    """How a call ended: a gRPC status code, its message, and the fields that said so."""

    code: int
    message: str
    trailers: Mapping[str, str] = field(default_factory=dict)


async def open_socket(target: Target) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
    if target.tls is None:
        return await asyncio.open_connection(target.host, target.port)
    target.tls.set_alpn_protocols(["h2"])
    return await asyncio.open_connection(
        target.host, target.port, ssl=target.tls, server_hostname=target.server_name or target.host
    )


class _Signal:
    def __init__(self) -> None:
        self._waiters: list[asyncio.Future[None]] = []

    def notify(self) -> None:
        waiters, self._waiters = self._waiters, []
        for waiter in waiters:
            with contextlib.suppress(asyncio.InvalidStateError):
                waiter.set_result(None)

    async def wait(self) -> None:
        waiter: asyncio.Future[None] = asyncio.get_running_loop().create_future()
        self._waiters.append(waiter)
        await waiter


def _message_frame(message: bytes) -> bytes:
    return b"\x00" + len(message).to_bytes(4, "big") + message


class CallStream:
    """One call on a connection: messages written and read, and the status it ends with."""

    def __init__(self, connection: Connection) -> None:
        self.status: Status | None = None
        self._connection = connection
        self._id = 0
        self._inbox: deque[bytes] = deque()
        self._failure: TransportError | None = None
        self._buffer = bytearray()
        self._http_status = 200
        self._fields: dict[str, str] = {}
        self._signal = _Signal()
        self._responded = False
        self._status_in_headers = False

    @property
    def responded(self) -> bool:
        """Whether the headers of the response arrived."""
        return self._responded

    async def until_response(self) -> None:
        """Returns once the response headers arrived, which is when the peer has taken the call.

        A response that is only a status, or that is not an HTTP 200, is awaited to its end, so
        that its status is there. Raises what ended the call when it ended with no response.
        """
        while True:
            if self._failure is not None:
                raise self._failure
            if self._responded and (not self._status_in_headers or self.status is not None):
                return
            await self._signal.wait()

    @property
    def has_unread(self) -> bool:
        """Whether a message arrived that no one has read."""
        return bool(self._inbox)

    async def write(self, message: bytes, *, last: bool = False) -> None:
        """Writes one message, ending this side of the call with it when `last`.

        Waits for the peer's flow control window. A call the peer already ended takes no more.
        """
        await self._connection._send(self, _message_frame(message), last=last)

    async def end(self) -> None:
        """Ends this side of the call with no more messages."""
        await self._connection._send(self, b"", last=True)

    async def read(self) -> bytes | None:
        """The next message, or None once the call ended with a status, which is then in `status`.

        Raises what ended the call otherwise, once the messages that arrived before it are read.
        """
        while True:
            if self._inbox:
                return self._inbox.popleft()
            if self._failure is not None:
                raise self._failure
            if self.status is not None:
                return None
            await self._signal.wait()

    def cancel(self) -> None:
        """Ends the call from this side: the peer is reset with CANCEL and a reader fails."""
        if self._finished():
            return
        self._inbox.clear()
        self._connection._reset(self, h2.errors.ErrorCodes.CANCEL)
        self._fail(StreamCancelled("the call was cancelled"))

    def _finished(self) -> bool:
        return self._failure is not None or self.status is not None

    def _fail(self, failure: TransportError) -> None:
        if self._finished():
            return
        self._failure = failure
        self._signal.notify()
        self._connection._close_if_retired()

    def _headers(self, headers: Iterable[tuple[object, object]] | None) -> None:
        for raw_name, raw_value in headers or []:
            name, value = str(raw_name), str(raw_value)
            if name == ":status":
                self._http_status = int(value)
            else:
                self._fields[name] = value

    def _response_started(self, event: h2.events.Event) -> None:
        if not isinstance(event, h2.events.ResponseReceived):
            return
        self._responded = True
        self._status_in_headers = "grpc-status" in self._fields or self._http_status != 200  # noqa: PLR2004
        self._signal.notify()

    def _data(self, data: bytes) -> None:
        if self._finished():
            return
        self._buffer.extend(data)
        while len(self._buffer) >= _PREFIX_SIZE:
            if self._buffer[0] & 1:
                self._connection._reset(self, h2.errors.ErrorCodes.CANCEL)
                self._fail(
                    StreamBroken("the peer sent a compressed message, which was not accepted")
                )
                return
            length = int.from_bytes(self._buffer[1:_PREFIX_SIZE], "big")
            if length > self._connection._max_message:
                self._connection._reset(self, h2.errors.ErrorCodes.CANCEL)
                self._fail(MessageTooLarge(f"the peer announced a message of {length} bytes"))
                return
            if len(self._buffer) < _PREFIX_SIZE + length:
                break
            self._inbox.append(bytes(self._buffer[_PREFIX_SIZE : _PREFIX_SIZE + length]))
            del self._buffer[: _PREFIX_SIZE + length]
        self._signal.notify()

    def _remote_ended(self) -> None:
        if self._finished():
            return
        if self._buffer:
            self._fail(StreamBroken("the response ended inside a message"))
        elif "grpc-status" in self._fields:
            try:
                code = int(self._fields["grpc-status"])
            except ValueError:
                self._fail(StreamBroken("the response carries a status that is no number"))
                return
            message = unquote(self._fields.get("grpc-message", ""))
            self.status = Status(code, message, dict(self._fields))
        elif self._http_status != 200:  # noqa: PLR2004
            code = _HTTP_STATUS_CODES.get(self._http_status, UNKNOWN)
            self.status = Status(code, f"http status {self._http_status}", dict(self._fields))
        else:
            self._fail(StreamBroken("the response ended without a status"))
        self._signal.notify()

    def _reset_by_peer(self, code: int) -> None:
        if self._finished():
            return
        if code == h2.errors.ErrorCodes.REFUSED_STREAM:
            self._fail(NeverWritten("the peer refused the stream"))
        else:
            self._fail(StreamBroken(f"the peer reset the stream with error code {code}"))


@dataclass
class _Opening:
    stream: CallStream
    headers: list[tuple[str, str]]
    opened: asyncio.Future[None]


class Connection:
    """One HTTP/2 connection to a node, over a socket this object opened and closes."""

    def __init__(
        self,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
        target: Target,
        max_message: int,
    ) -> None:
        self._reader = reader
        self._writer = writer
        self._target = target
        self._max_message = max_message
        self._h2 = h2.connection.H2Connection(
            config=h2.config.H2Configuration(client_side=True, header_encoding="utf-8")
        )
        self._streams: dict[int, CallStream] = {}
        self._queue: deque[_Opening] = deque()
        self._lost: str | None = None
        self._going_away = False
        self._retired = False
        self._closing: asyncio.Task[None] | None = None
        self._goaways = GoawayFilter()
        self._window = _Signal()
        self._queued = _Signal()
        self._lost_signal = _Signal()
        self._task: asyncio.Task[None]

    @classmethod
    async def open(
        cls,
        target: Target,
        *,
        time: Time,
        connect_timeout: float = DEFAULT_CONNECT_TIMEOUT,
        max_message: int = DEFAULT_MAX_MESSAGE,
        opener: Callable[
            [Target], Awaitable[tuple[asyncio.StreamReader, asyncio.StreamWriter]]
        ] = open_socket,
    ) -> Connection:
        """Connects within `connect_timeout`; failing to is `ConnectFailed`, never written."""
        try:
            reader, writer = await time.timeout(waits.CONNECT, connect_timeout, opener(target))
        except (OSError, Elapsed) as error:
            message = f"no connection to {target.authority}: {error}"
            raise ConnectFailed(message) from error
        return cls._started(reader, writer, target, max_message)

    @classmethod
    def _started(
        cls,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
        target: Target,
        max_message: int,
    ) -> Connection:
        connection = cls(reader, writer, target, max_message)
        connection._h2.initiate_connection()
        connection._flush()
        connection._task = asyncio.create_task(connection._read_loop())
        return connection

    async def open_stream(
        self,
        path: str,
        *,
        metadata: Mapping[str, str] | None = None,
        timeout_ms: int | None = None,
    ) -> CallStream:
        """Opens a call and returns once its request headers are handed to the socket.

        A connection that is lost or going away, or that is lost while the call waits for a stream
        slot, is `NeverWritten`: nothing of the call was handed to the socket.
        """
        headers = [
            (":method", "POST"),
            (":scheme", "https" if self._target.tls is not None else "http"),
            (":path", path),
            (":authority", self._target.authority),
            ("content-type", "application/grpc"),
            ("te", "trailers"),
        ]
        if timeout_ms is not None:
            headers.append(("grpc-timeout", f"{timeout_ms}m"))
        headers.extend((name.lower(), value) for name, value in (metadata or {}).items())
        self._refuse_when_unusable()
        stream = CallStream(self)
        opening = _Opening(stream, headers, asyncio.get_running_loop().create_future())
        if self._queue or not self._has_slot():
            self._queue.append(opening)
            self._queued.notify()
            await opening.opened
        else:
            self._start(opening)
        return stream

    @property
    def is_usable(self) -> bool:
        """Whether a new call may be opened on this connection."""
        return self._lost is None and not self._going_away and not self._retired

    @property
    def is_alive(self) -> bool:
        """Whether the connection is not lost."""
        return self._lost is None

    def retire(self) -> None:
        """Takes no new call and closes once the calls open on it have ended."""
        self._retired = True
        self._close_if_retired()

    def _close_if_retired(self) -> None:
        if (
            self._retired
            and self._closing is None
            and all(stream._finished() for stream in self._streams.values())
        ):
            self._closing = asyncio.ensure_future(self.aclose())

    async def until_queued(self, count: int) -> None:
        """Returns once `count` calls wait for a stream slot."""
        while len(self._queue) < count:
            await self._queued.wait()

    async def until_lost(self) -> None:
        """Returns once the connection is lost."""
        while self._lost is None:
            await self._lost_signal.wait()

    async def aclose(self) -> None:
        """Closes the connection, which breaks the calls still on it."""
        if self._lost is None:
            with contextlib.suppress(h2.exceptions.H2Error):
                self._h2.close_connection()
                self._flush()
            self._lose("the connection was closed here")
        self._task.cancel()
        # `asyncio.wait`, not an await of the task with its CancelledError caught: that makes
        # coverage.py lose the line the caller resumes at (coveragepy#2124).
        await asyncio.wait({self._task})
        if not self._task.cancelled():
            self._task.exception()
        with contextlib.suppress(OSError):
            await self._writer.wait_closed()

    def _refuse_when_unusable(self) -> None:
        if self._lost is not None:
            message = f"the connection is lost: {self._lost}"
            raise NeverWritten(message)
        if self._going_away:
            message = "the node asked for this connection to close"
            raise NeverWritten(message)

    def _has_slot(self) -> bool:
        limit = self._h2.remote_settings.max_concurrent_streams
        return self._h2.open_outbound_streams < limit

    def _start(self, opening: _Opening) -> None:
        try:
            stream_id = self._h2.get_next_available_stream_id()
            self._h2.send_headers(stream_id, opening.headers)
        except h2.exceptions.H2Error as error:
            message = f"the call could not be opened: {error}"
            raise NeverWritten(message) from error
        opening.stream._id = stream_id
        self._streams[stream_id] = opening.stream
        self._flush()

    def _drain_queue(self) -> None:
        while self._queue:
            opening = self._queue[0]
            if opening.opened.done():
                self._queue.popleft()
                continue
            if self._lost is not None or self._going_away:
                self._queue.popleft()
                reason = self._lost or "the node asked for this connection to close"
                opening.opened.set_exception(NeverWritten(f"the call never left: {reason}"))
                continue
            if not self._has_slot():
                return
            self._queue.popleft()
            try:
                self._start(opening)
            except NeverWritten as error:
                opening.opened.set_exception(error)
            else:
                opening.opened.set_result(None)

    async def _send(self, stream: CallStream, data: bytes, *, last: bool) -> None:
        remaining = memoryview(data)
        while True:
            if stream._failure is not None:
                raise stream._failure
            if stream.status is not None:
                return
            window = min(
                self._h2.local_flow_control_window(stream._id),
                self._h2.max_outbound_frame_size,
            )
            if window <= 0:
                await self._window.wait()
                continue
            chunk = remaining[:window]
            remaining = remaining[window:]
            final = last and not remaining
            try:
                self._h2.send_data(stream._id, bytes(chunk), end_stream=final)
            except h2.exceptions.H2Error as error:
                message = f"the call could not be written: {error}"
                raise StreamBroken(message) from error
            self._flush()
            if not remaining:
                break
        try:
            await self._writer.drain()
        except OSError as error:
            message = f"the connection failed while writing: {error}"
            raise StreamBroken(message) from error

    def _reset(self, stream: CallStream, code: h2.errors.ErrorCodes) -> None:
        with contextlib.suppress(h2.exceptions.H2Error):
            self._h2.reset_stream(stream._id, error_code=code)
            self._flush()

    def _flush(self) -> None:
        data = self._h2.data_to_send()
        if data and not self._writer.is_closing():
            self._writer.write(data)

    def _lose(self, reason: str) -> None:
        if self._lost is not None:
            return
        self._lost = reason
        for stream in self._streams.values():
            stream._fail(StreamBroken(reason))
        self._drain_queue()
        self._window.notify()
        self._lost_signal.notify()
        self._writer.close()

    async def _read_loop(self) -> None:
        try:
            while True:
                data = await self._reader.read(_READ_SIZE)
                if not data:
                    self._lose("the node closed the connection")
                    return
                passed, goaway = self._goaways.feed(data)
                if goaway:
                    self._going_away = True
                for event in self._h2.receive_data(passed):
                    self._on_event(event)
                self._flush()
                self._drain_queue()
        except (OSError, h2.exceptions.H2Error) as error:
            with contextlib.suppress(h2.exceptions.H2Error):
                self._h2.close_connection(error_code=h2.errors.ErrorCodes.PROTOCOL_ERROR)
                self._flush()
            self._lose(f"the connection failed: {error}")
        finally:
            self._lose("the connection ended")

    def _on_event(self, event: h2.events.Event) -> None:
        if isinstance(event, h2.events.ResponseReceived | h2.events.TrailersReceived):
            stream = self._streams.get(event.stream_id)
            if stream is not None:
                stream._headers(event.headers)
                stream._response_started(event)
        elif isinstance(event, h2.events.DataReceived):
            self._h2.acknowledge_received_data(event.flow_controlled_length, event.stream_id)
            stream = self._streams.get(event.stream_id)
            if stream is not None:
                stream._data(event.data or b"")
        elif isinstance(event, h2.events.StreamEnded):
            stream = self._streams.pop(event.stream_id, None)
            if stream is not None:
                stream._remote_ended()
                self._close_if_retired()
        elif isinstance(event, h2.events.StreamReset):
            stream = self._streams.pop(event.stream_id, None)
            if stream is not None:
                stream._reset_by_peer(int(event.error_code))
                self._close_if_retired()
        elif isinstance(event, h2.events.WindowUpdated | h2.events.RemoteSettingsChanged):
            self._window.notify()
