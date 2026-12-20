"""The streaming calls of a caller: a request-stream read as items, a stream-request and a channel
written through a sender. A stream opens its call on its first use and sends it once."""

from __future__ import annotations

import asyncio
import contextlib
from dataclasses import dataclass, replace
from typing import TYPE_CHECKING, Any, ClassVar, Generic, Self, TypeVar

from google.protobuf.message import DecodeError, Message

from ostrel.call import cancel_reason, prepare
from ostrel.conversation import (
    Accepted,
    StreamBroke,
    StreamCredits,
    StreamFinal,
    StreamItem,
)
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.gateway_rpcs import RpcFailed
from ostrel.ops import ChannelOp, Op, RequestStreamOp, StreamRequestOp, error_of, result_of
from ostrel.outcome import (
    CallFailed,
    Completion,
    Executed,
    Interruption,
    ProtocolBroken,
    ProtocolViolation,
    ReportedError,
    Response,
    ServerFrameKind,
    StreamBreak,
    Violation,
)
from ostrel.propagation import CallSpan
from ostrel.transport import TransportError

if TYPE_CHECKING:
    from types import TracebackType

    from ostrel.call import Call, CallOptions
    from ostrel.conversation import AcceptedCall, Conversation, StreamRead
    from ostrel.gateway_rpcs import Gateway
    from ostrel.snapshot import CallSnapshot

Req = TypeVar("Req", bound=Message)
Resp = TypeVar("Resp", bound=Message)

DROPPED_SENDER = "the sender was dropped before it was closed"
"""Why a sender that was aborted before it was closed cancels the call."""


class SendError(Exception):
    """An item that was not sent."""


class ItemTooLarge(SendError):  # noqa: N818
    """An item no grant can cover, because it is larger than the window of the call."""

    def __init__(self, length: int, window: int) -> None:
        super().__init__(
            f"an item of {length} bytes is larger than the window of {window} bytes, "
            "so no grant can cover it"
        )
        self.length = length
        self.window = window


class CallEnded(SendError):  # noqa: N818
    """The call ended, so nothing more can be sent on it."""

    def __init__(self) -> None:
        super().__init__("the call has ended")


class SenderClosed(SendError):  # noqa: N818
    """The sender was closed or aborted."""

    def __init__(self) -> None:
        super().__init__("the sender was closed")


class StreamNotOpenError(RuntimeError):
    """The call of a stream was asked for before the stream was used."""

    def __init__(self) -> None:
        super().__init__("the stream has no call yet: it opens on its first use")


class StreamClosedError(RuntimeError):
    """A stream that was closed before it opened was asked to open."""

    def __init__(self) -> None:
        super().__init__("the stream was closed before it opened")


@dataclass
class Credit:
    """What a caller may still send on the stream of a call: the items and bytes the node granted
    and the caller has not used."""

    items: int
    bytes: int

    def add(self, items: int, nbytes: int) -> None:
        """Adds what the node granted, saturating at what the wire can say."""
        self.items = min(self.items + items, _MAX_ITEMS)
        self.bytes = min(self.bytes + nbytes, _MAX_BYTES)

    def try_take(self, length: int) -> bool:
        """Uses one item of `length` bytes if the credit covers both, and leaves it as it was if
        not."""
        if self.items == 0 or self.bytes < length:
            return False
        self.items -= 1
        self.bytes -= length
        return True


_MAX_ITEMS = 2**32 - 1
_MAX_BYTES = 2**64 - 1


class _Signal:
    """Wakes whoever waits when something changed that they may be waiting for."""

    def __init__(self) -> None:
        self._waiters: list[asyncio.Future[None]] = []

    def notify(self) -> None:
        waiters, self._waiters = self._waiters, []
        for waiter in waiters:
            if not waiter.done():
                waiter.set_result(None)

    async def wait(self) -> None:
        waiter: asyncio.Future[None] = asyncio.get_running_loop().create_future()
        self._waiters.append(waiter)
        await waiter


@dataclass(frozen=True)
class _Ended:
    """What a stream of items carries last: how the call ended, or None where the caller closed
    the stream."""

    completion: Completion | None


def _broke(failure: Interruption) -> Completion:
    return CallFailed.interrupted(failure)


def _out_of_place(frame: ServerFrameKind) -> Completion:
    violation = ProtocolViolation(Violation.UNEXPECTED_FRAME, frame.value)
    return _broke(Interruption.protocol(violation))


class _Running:
    """A streaming call Ostrel accepted: the task that reads its stream, the task that writes
    what the caller sends, and what they share."""

    def __init__(
        self,
        conversation: Conversation,
        call: AcceptedCall,
        *,
        receives_items: bool,
        sends_items: bool,
        first_length: int | None,
    ) -> None:
        self.conversation = conversation
        self.call = call
        self._receives_items = receives_items
        self._sends_items = sends_items
        self.credit = Credit(call.up_credits, call.up_credit_bytes)
        if first_length is not None:
            self.credit.try_take(first_length)
        self.window_bytes = call.up_credit_bytes
        self.next_seq = 1 if first_length is None else 2
        self.ended = False
        self.sender_done = False
        self.items: asyncio.Queue[bytes | _Ended] = asyncio.Queue()
        self.completion: asyncio.Future[Completion] = asyncio.get_running_loop().create_future()
        self._changed = _Signal()
        self._outbox: asyncio.Queue[pb.InvokeClientFrame | None] = asyncio.Queue()
        self._writer = asyncio.ensure_future(self._write_up())
        self._pump = asyncio.ensure_future(self._read_down())

    def write(self, frame: pb.InvokeClientFrame) -> None:
        """Queues one frame for the stream. What it holds is bounded by the window, since a grant
        is written only for an item the node was allowed to send."""
        self._outbox.put_nowait(frame)

    def grant(self, length: int) -> None:
        """Tells the node the caller took one item of `length` bytes."""
        self.write(pb.InvokeClientFrame(credits=pb.Credits(items=1, bytes=length)))

    async def take_credit(self, length: int) -> None:
        """Waits until the grant covers one item of `length` bytes and uses it, or until the call
        ends or the sender is done."""
        while True:
            if self.ended:
                raise CallEnded
            if self.sender_done:
                raise SenderClosed
            if self.credit.try_take(length):
                return
            await self._changed.wait()

    def finish_sender(self) -> None:
        """Marks the sender done, which wakes a send that waits for credit."""
        self.sender_done = True
        self._changed.notify()

    def end(self, completion: Completion | None) -> None:
        """Records how the call ended, once: `None` where the caller closed the stream."""
        if self.ended:
            return
        self.ended = True
        self._changed.notify()
        self.items.put_nowait(_Ended(completion))
        lost = _broke(Interruption.stream_lost(StreamBreak.closed()))
        self.completion.set_result(lost if completion is None else completion)

    async def close(self) -> None:
        """Ends the stream from this side. What was queued for the node is written first, so that
        a sender aborted just before reaches it."""
        if not self.ended:
            self._outbox.put_nowait(None)
            await asyncio.wait({self._writer})
        self._pump.cancel()
        self._writer.cancel()
        self.end(None)
        for task in (self._pump, self._writer):
            with contextlib.suppress(asyncio.CancelledError):
                await task
        await self.conversation.aclose()

    async def _write_up(self) -> None:
        while (frame := await self._outbox.get()) is not None:
            try:
                await self.conversation.write(frame)
            except TransportError:
                return

    async def _read_down(self) -> None:
        completion = await self._read_until_the_end()
        self.end(completion)
        self._writer.cancel()
        await self.conversation.aclose()

    async def _read_until_the_end(self) -> Completion:
        while True:
            try:
                read = await self.conversation.read_streaming()
            except StreamBroke as broken:
                return _broke(Interruption.stream_lost(broken.broken))
            except ProtocolBroken as broken:
                return _broke(Interruption.protocol(broken.violation))
            ended = self._on(read)
            if ended is not None:
                return ended

    def _on(self, read: StreamRead) -> Completion | None:
        if isinstance(read, StreamFinal):
            return read.completion
        if isinstance(read, Accepted):
            return _broke(Interruption.protocol(ProtocolViolation(Violation.ACCEPTED_TWICE)))
        if isinstance(read, StreamItem):
            if not self._receives_items:
                return _out_of_place(ServerFrameKind.ITEM)
            self.items.put_nowait(read.payload)
            return None
        if not self._sends_items:
            return _out_of_place(ServerFrameKind.CREDITS)
        self._add(read)
        return None

    def _add(self, granted: StreamCredits) -> None:
        self.credit.add(granted.items, granted.bytes)
        self._changed.notify()


def _unreadable(error: DecodeError) -> CallFailed:
    reason = f"the response does not decode: {error}"
    failure = CallFailed.interrupted(Interruption.unreadable_response(reason, Executed.YES))
    failure.__cause__ = error
    return failure


def _before_accepted(read: StreamRead) -> CallFailed:
    if isinstance(read, StreamFinal):
        if isinstance(read.completion, CallFailed):
            return read.completion
        violation = ProtocolViolation(Violation.COMPLETED_BEFORE_ACCEPTED)
    elif isinstance(read, StreamItem):
        violation = ProtocolViolation(Violation.BEFORE_ACCEPTED, ServerFrameKind.ITEM.value)
    else:
        violation = ProtocolViolation(Violation.BEFORE_ACCEPTED, ServerFrameKind.CREDITS.value)
    return CallFailed.interrupted(Interruption.protocol(violation))


class _Stream(Generic[Req, Resp]):
    """A streaming call that opens on its first use, is sent once and is never recovered."""

    _receives_items: ClassVar[bool]
    _sends_items: ClassVar[bool]

    def __init__(
        self,
        gateway: Gateway,
        op: Op[Req, Resp, Any],
        call: Call,
    ) -> None:
        self._gateway = gateway
        self._op = op
        self._call = call
        self._running: _Running | None = None
        self._failure: CallFailed | None = None
        self._closed = False
        self._finished = False
        self._opening = asyncio.Lock()
        self._sending = asyncio.Lock()

    @property
    def call_id(self) -> str:
        """The call Ostrel accepted, which exists once the stream opened."""
        if self._running is None:
            raise StreamNotOpenError
        return self._running.call.call_id

    async def open(self) -> str:
        """Opens the call and answers its id once Ostrel accepted it, or raises how it ended
        before. A stream that failed to open stays failed."""
        return (await self._started()).call.call_id

    async def cancel(self, reason: str = "") -> CallSnapshot:
        """Asks Ostrel to stop the call for every party waiting on it."""
        request = pb.CancelRequest(reason=cancel_reason(reason))
        request.call_id = (await self._started()).call.call_id
        return await self._gateway.cancel(request)

    async def aclose(self) -> None:
        """Closes the stream and the connection of its call. It writes no detach and no cancel,
        but what the sender queued."""
        async with self._opening:
            self._closed = True
            if self._running is not None:
                await self._running.close()

    async def __aenter__(self) -> Self:
        return self

    async def __aexit__(
        self,
        _kind: type[BaseException] | None,
        _error: BaseException | None,
        _traceback: TracebackType | None,
    ) -> None:
        await self.aclose()

    def _current(self) -> _Running | None:
        return self._running

    async def _started(self) -> _Running:
        if (running := self._current()) is not None:
            return running
        async with self._opening:
            if (running := self._current()) is not None:
                return running
            if self._failure is not None:
                raise self._failure
            if self._closed:
                raise StreamClosedError
            try:
                self._running = await self._start()
            except CallFailed as failure:
                self._failure = failure
                raise
            return self._running

    async def _start(self) -> _Running:
        span = CallSpan(self._call.op)
        try:
            return await self._opened(replace(self._call, trace=span.trace()), span)
        except CallFailed as failure:
            span.failed(f"the call failed with {failure.code.name}")
            raise
        finally:
            span.end()

    async def _opened(self, call: Call, span: CallSpan) -> _Running:
        try:
            conversation = await self._gateway.invoke_streaming(call.header())
        except RpcFailed as failed:
            raise CallFailed.interrupted(failed.before_accepted()) from failed
        try:
            accepted = await self._accepted(conversation)
        except BaseException:
            await conversation.aclose()
            raise
        span.accepted(accepted.call_id)
        first = self._call.request if self._sends_items else None
        return _Running(
            conversation,
            accepted,
            receives_items=self._receives_items,
            sends_items=self._sends_items,
            first_length=None if first is None else len(first),
        )

    @staticmethod
    async def _accepted(conversation: Conversation) -> AcceptedCall:
        try:
            read = await conversation.read_streaming()
        except StreamBroke as broken:
            raise CallFailed.interrupted(Interruption.before_accepted(broken.broken)) from broken
        except ProtocolBroken as broken:
            raise CallFailed.interrupted(Interruption.protocol(broken.violation)) from broken
        if isinstance(read, Accepted):
            return read.call
        raise _before_accepted(read)


class _Reading(_Stream[Req, Resp]):
    """A stream whose responder sends items."""

    _receives_items = True

    def __aiter__(self) -> _Reading[Req, Resp]:
        return self

    async def __anext__(self) -> Resp:
        """The next item, or how the call ended, once; then the end of the iteration."""
        if self._finished or (self._closed and self._running is None):
            raise StopAsyncIteration
        try:
            running = await self._started()
        except CallFailed:
            self._finished = True
            raise
        entry = await running.items.get()
        if isinstance(entry, _Ended):
            self._finished = True
            self._end_of(entry.completion)
            raise StopAsyncIteration
        running.grant(len(entry))
        try:
            return self._op.response.FromString(entry)
        except DecodeError as error:
            unreadable = _unreadable(error)
        self._finished = True
        try:
            raise unreadable
        finally:
            await self.aclose()

    def _end_of(self, completion: Completion | None) -> None:
        """Raises how the call ended, unless it ended with no payload and no failure."""
        if isinstance(completion, Response):
            if completion.payload:
                violation = ProtocolViolation(Violation.PAYLOAD_ON_A_STREAM_END)
                raise CallFailed.interrupted(Interruption.protocol(violation))
        elif isinstance(completion, ReportedError):
            raise error_of(self._op, completion)
        elif completion is not None:
            raise completion


class ServerStream(_Reading[Any, Resp]):
    """The items of a request-stream, in order. Taking an item grants the responder credit for
    one more, and no sooner. The end of the iteration is the call ending OK; a declared error
    or a failure is raised once, in place of the next item."""

    _sends_items = False


class _Writing(_Stream[Req, Resp]):
    """A stream the caller sends items on."""

    _sends_items = True

    async def send(self, item: Req) -> None:
        """Writes one item once the grant covers it, waiting for credit while it does not."""
        running = await self._started()
        async with self._sending:
            if running.sender_done:
                raise SenderClosed
            payload = item.SerializeToString()
            length = len(payload)
            if running.window_bytes > 0 and length > running.window_bytes:
                raise ItemTooLarge(length, running.window_bytes)
            await running.take_credit(length)
            running.write(pb.InvokeClientFrame(item=pb.Item(seq=running.next_seq, payload=payload)))
            running.next_seq += 1

    async def close(self) -> None:
        """Half-closes the call: the caller sends nothing more. It needs no credit, and follows the
        items sent."""
        running = await self._started()
        async with self._sending:
            if running.sender_done:
                raise SenderClosed
            if running.ended:
                raise CallEnded
            running.finish_sender()
            running.write(pb.InvokeClientFrame(half_close=pb.HalfClose(seq=running.next_seq)))

    def abort(self) -> None:
        """Drops the sender without closing it: the call is cancelled, and the stream stays to
        read how it ended."""
        running = self._running
        if running is None:
            self._closed = True
            return
        if running.sender_done:
            return
        running.finish_sender()
        # Rust skips this write once the call ended. Here the writer is cancelled in the same step
        # that marks the end, so a frame queued after it is never written and no guard is needed.
        running.write(pb.InvokeClientFrame(cancel=pb.CancelCall(reason=DROPPED_SENDER)))

    async def aclose(self) -> None:
        """Closes the stream; a sender not closed cancels the call first."""
        self.abort()
        await super().aclose()


class ClientStream(_Writing[Req, Resp]):
    """A stream-request: the caller sends items and half-closes, and the responder answers once."""

    _receives_items = False

    async def completion(self) -> Completion:
        """How the call ended, which is what the responder answered once the caller half-closed.
        A stream closed before the call ended says it was lost."""
        running = await self._started()
        return await asyncio.shield(running.completion)

    async def result(self) -> Resp:
        """The response, or the exception the call ended with."""
        return result_of(self._op, await self.completion())


class BidiStream(_Writing[Req, Resp], _Reading[Req, Resp]):
    """A channel: items go both ways, and the call ends when the responder completes. Closing the
    sender does not end what the responder sends."""


_PATTERNS: dict[str, type[Op[Any, Any, Any]]] = {
    "request_stream": RequestStreamOp,
    "stream_request": StreamRequestOp,
    "channel": ChannelOp,
}


def streaming_call(
    op: Op[Any, Any, Any],
    method: str,
    request: Message | None,
    options: CallOptions,
    wall: float,
) -> Call:
    """The call the client method `method` makes, or why no one can make it."""
    kind = _PATTERNS[method]
    if not isinstance(op, kind):
        message = f"{method} takes a {kind.__name__}, not a {type(op).__name__}"
        raise TypeError(message)
    if "on_progress" in options:
        detail = "a streaming call takes no progress observer"
        raise CallFailed.interrupted(Interruption.invalid_request(detail))
    return prepare(op, request, options, wall)
