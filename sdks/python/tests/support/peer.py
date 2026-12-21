"""A scripted HTTP/2 peer: a node whose every frame is a move the test makes.

The peer answers nothing by itself. A test takes the connection a client made, takes the request
on it, reads what the client wrote and decides what, if anything, comes back, so that no order is
left to timing.
"""

from __future__ import annotations

import asyncio
import contextlib
import struct
from dataclasses import dataclass
from typing import TYPE_CHECKING

import h2.config
import h2.connection
import h2.errors
import h2.events
import h2.exceptions
import h2.settings
import hyperframe.frame

from support.aio import bounded

if TYPE_CHECKING:
    import ssl
    from collections.abc import AsyncIterator

PREFIX = struct.Struct(">BI")


def framed(payload: bytes) -> bytes:
    """The gRPC length-prefixed form of one message."""
    return PREFIX.pack(0, len(payload)) + payload


class _Signal:
    def __init__(self) -> None:
        self._waiters: list[asyncio.Future[None]] = []

    def notify(self) -> None:
        waiters, self._waiters = self._waiters, []
        for waiter in waiters:
            if not waiter.done():
                waiter.set_result(None)

    def waiter(self) -> asyncio.Future[None]:
        """A future the next `notify` resolves, registered now: a wait that is registered inside a
        task the caller starts later can miss a notify that lands in between."""
        waiter: asyncio.Future[None] = asyncio.get_running_loop().create_future()
        self._waiters.append(waiter)
        return waiter

    async def wait(self) -> None:
        await self.waiter()


class PeerStream:
    """One request the client opened on a connection of the peer."""

    def __init__(self, connection: PeerConnection, stream_id: int, headers: dict[str, str]) -> None:
        self.headers = headers
        self._connection = connection
        self._id = stream_id
        self._buffer = b""
        self._ended = False
        self._responded = False
        self._reset_by_client: h2.errors.ErrorCodes | None = None
        self._signal = _Signal()

    def _received(self, data: bytes) -> None:
        self._buffer += data
        self._signal.notify()

    def _ended_by_client(self) -> None:
        self._ended = True
        self._signal.notify()

    async def message(self) -> bytes:
        """The next message the client wrote, waiting for it."""
        while True:
            if len(self._buffer) >= PREFIX.size:
                _flag, length = PREFIX.unpack(self._buffer[: PREFIX.size])
                if len(self._buffer) >= PREFIX.size + length:
                    payload = self._buffer[PREFIX.size : PREFIX.size + length]
                    self._buffer = self._buffer[PREFIX.size + length :]
                    return payload
            if self._ended:
                message = "the client ended its side of the stream before another message"
                raise AssertionError(message)
            await bounded("a message of the client", self._signal.waiter())

    def unread(self) -> int:
        """How many bytes the client wrote that no test read."""
        return len(self._buffer)

    async def reset_by_client(self) -> h2.errors.ErrorCodes:
        """The code the client reset the stream with, waiting for the reset."""
        while self._reset_by_client is None:
            await bounded("the client to reset the stream", self._signal.waiter())
        return self._reset_by_client

    def _reset_received(self, code: h2.errors.ErrorCodes) -> None:
        self._reset_by_client = code
        self._signal.notify()

    async def half_closed(self) -> None:
        """Returns once the client ended its side of the stream."""
        while not self._ended:
            await bounded("the client to end its side", self._signal.waiter())

    def respond(self) -> None:
        """Sends the response headers, once."""
        if self._responded:
            return
        self._responded = True
        self._connection._h2.send_headers(
            self._id, [(":status", "200"), ("content-type", "application/grpc")]
        )
        self._connection._flush()

    def send(self, payload: bytes) -> None:
        """Sends one message to the client."""
        self.send_raw(framed(payload))

    def send_raw(self, data: bytes) -> None:
        """Sends bytes as they are, which a test uses to break the framing."""
        self.respond()
        size = self._connection._h2.max_outbound_frame_size
        for start in range(0, len(data), size):
            self._connection._h2.send_data(self._id, data[start : start + size])
        self._connection._flush()

    def finish(self, status: int = 0, message: str = "", **trailers: str) -> None:
        """Ends the response with a status: trailers, or trailers only before any response."""
        fields = [("grpc-status", str(status))]
        if message:
            fields.append(("grpc-message", message))
        fields.extend((name.replace("_", "-"), value) for name, value in trailers.items())
        if not self._responded:
            fields = [(":status", "200"), ("content-type", "application/grpc"), *fields]
            self._responded = True
        self._connection._h2.send_headers(self._id, fields, end_stream=True)
        self._connection._flush()

    def answer_in_one_write(self, payload: bytes, status: int, message: str = "") -> None:
        """Sends the headers, one message and the trailers in a single write, so that a client
        reads all three at once."""
        self._responded = True
        h2_connection = self._connection._h2
        h2_connection.send_headers(
            self._id, [(":status", "200"), ("content-type", "application/grpc")]
        )
        h2_connection.send_data(self._id, framed(payload))
        fields = [("grpc-status", str(status))]
        if message:
            fields.append(("grpc-message", message))
        h2_connection.send_headers(self._id, fields, end_stream=True)
        self._connection._flush()

    def end_without_status(self) -> None:
        """Ends the response with no trailers at all."""
        self.respond()
        self._connection._h2.send_data(self._id, b"", end_stream=True)
        self._connection._flush()

    def refuse_with_http_status(self, status: int) -> None:
        """Answers with a plain HTTP status and no gRPC at all, as a proxy does."""
        self._responded = True
        self._connection._h2.send_headers(self._id, [(":status", str(status))], end_stream=True)
        self._connection._flush()

    def reset(self, code: h2.errors.ErrorCodes) -> None:
        """Resets the stream with `code`."""
        self._connection._h2.reset_stream(self._id, error_code=code)
        self._connection._flush()


class PeerConnection:
    """One connection a client made to the peer."""

    def __init__(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self._reader = reader
        self._writer = writer
        self._h2 = h2.connection.H2Connection(
            config=h2.config.H2Configuration(client_side=False, header_encoding="utf-8")
        )
        self._requests: asyncio.Queue[PeerStream] = asyncio.Queue()
        self._streams: dict[int, PeerStream] = {}
        self._closed = asyncio.Event()
        self._task: asyncio.Task[None] | None = None

    def start(self) -> None:
        self._h2.initiate_connection()
        self._flush()
        self._task = asyncio.create_task(self._read_loop())

    def _flush(self) -> None:
        data = self._h2.data_to_send()
        if data and not self._writer.is_closing():
            self._writer.write(data)

    async def request(self) -> PeerStream:
        """The next request the client opened, waiting for it."""
        return await bounded("a request of the client", self._requests.get())

    def unread_requests(self) -> int:
        """How many requests the client opened that no test took yet."""
        return self._requests.qsize()

    def advertise_max_concurrent_streams(self, limit: int) -> None:
        """Tells the client how many streams it may have open at once."""
        self._h2.update_settings({h2.settings.SettingCodes.MAX_CONCURRENT_STREAMS: limit})
        self._flush()

    def goaway(self, last_stream_id: int = 0) -> None:
        """Sends GOAWAY, which closes nothing by itself and leaves the peer free to answer."""
        frame = hyperframe.frame.GoAwayFrame(0, last_stream_id=last_stream_id, error_code=0)
        self._writer.write(frame.serialize())

    def abort(self) -> None:
        """Resets the TCP connection instead of closing it."""
        self._writer.transport.abort()

    def garbage(self, data: bytes) -> None:
        """Writes bytes to the connection as they are, which a test uses to break the framing."""
        self._writer.write(data)

    def close(self) -> None:
        """Closes the connection the way a peer that went away does."""
        self._writer.close()

    async def until_closed(self) -> None:
        """Returns once the client closed the connection or it ended."""
        await bounded("the connection to close", self._closed.wait())

    async def _read_loop(self) -> None:
        try:
            while data := await self._reader.read(65536):
                for event in self._h2.receive_data(data):
                    self._handle(event)
                self._flush()
        except (ConnectionError, h2.exceptions.ProtocolError):
            pass
        finally:
            self._closed.set()
            for stream in self._streams.values():
                stream._signal.notify()

    def _handle(self, event: h2.events.Event) -> None:
        if isinstance(event, h2.events.RequestReceived):
            headers = {str(name): str(value) for name, value in event.headers or []}
            stream = PeerStream(self, event.stream_id, headers)
            self._streams[event.stream_id] = stream
            self._requests.put_nowait(stream)
        elif isinstance(event, h2.events.DataReceived):
            self._h2.acknowledge_received_data(event.flow_controlled_length, event.stream_id)
            self._streams[event.stream_id]._received(event.data or b"")
        elif isinstance(event, h2.events.StreamEnded):
            self._streams[event.stream_id]._ended_by_client()
        elif isinstance(event, h2.events.StreamReset):
            code = h2.errors.ErrorCodes(event.error_code)
            self._streams[event.stream_id]._reset_received(code)

    async def aclose(self) -> None:
        self._writer.close()
        if self._task is not None:
            self._task.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await self._task
        with contextlib.suppress(ConnectionError, OSError):
            await self._writer.wait_closed()


@dataclass(frozen=True)
class Listening:
    """Where a peer listens, read back from the socket that bound it."""

    host: str
    port: int


class ScriptedPeer:
    """A listener whose connections a test takes one by one."""

    def __init__(self) -> None:
        self._connections: asyncio.Queue[PeerConnection] = asyncio.Queue()
        self._all: list[PeerConnection] = []
        self._server: asyncio.Server | None = None
        self.listening = Listening("127.0.0.1", 0)

    @classmethod
    @contextlib.asynccontextmanager
    async def listen(cls, tls: ssl.SSLContext | None = None) -> AsyncIterator[ScriptedPeer]:
        """A peer listening on a port of its own, which is closed with everything it accepted."""
        peer = cls()
        server = await asyncio.start_server(peer._accept, "127.0.0.1", 0, ssl=tls)
        peer._server = server
        peer.listening = Listening("127.0.0.1", server.sockets[0].getsockname()[1])
        try:
            yield peer
        finally:
            server.close()
            for connection in peer._all:
                await connection.aclose()
            await server.wait_closed()

    async def _accept(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        connection = PeerConnection(reader, writer)
        self._all.append(connection)
        connection.start()
        self._connections.put_nowait(connection)

    async def connection(self) -> PeerConnection:
        """The next connection a client made, waiting for it."""
        return await bounded("a connection of the client", self._connections.get())

    def connections_made(self) -> int:
        """How many connections were accepted so far."""
        return len(self._all)
