"""The streaming attempts of a responder: the ends a handler reads its caller's items from and
writes its own to, and what the Session owes the node for them."""

from __future__ import annotations

import asyncio
import enum
import logging
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any, Generic, TypeVar

from google.protobuf.message import DecodeError

from ostrel.responder.item_credit import ItemCredit
from ostrel.responder.pattern import StreamKind

if TYPE_CHECKING:
    from collections.abc import Callable

    from ostrel.responder.cancelled import Cancelled
    from ostrel.responder.pattern import StreamStart
    from ostrel.responder.signal import Signal
    from ostrel.responder.stop import Stop

T = TypeVar("T")
_LOG = logging.getLogger("ostrel.responder")


class IncomingFault(enum.Enum):
    UNDECODABLE = enum.auto()
    OUT_OF_ORDER = enum.auto()
    ITEM_AFTER_HALF_CLOSE = enum.auto()
    STOPPED = enum.auto()


class IncomingError(Exception):
    """Why the caller's items cannot be read on."""

    def __init__(
        self,
        fault: IncomingFault,
        *,
        description: str = "",
        expected: int | None = None,
        got: int | None = None,
        cancelled: Cancelled | None = None,
    ) -> None:
        super().__init__(_incoming_text(fault, description, expected, got, cancelled))
        self.fault = fault
        self.description = description
        self.expected = expected
        self.got = got
        self.cancelled = cancelled


def _incoming_text(
    fault: IncomingFault,
    description: str,
    expected: int | None,
    got: int | None,
    cancelled: Cancelled | None,
) -> str:
    if fault is IncomingFault.UNDECODABLE:
        return f"an item of the caller does not decode: {description}"
    if fault is IncomingFault.OUT_OF_ORDER:
        return f"the caller's item {got} came where item {expected} was due"
    if fault is IncomingFault.ITEM_AFTER_HALF_CLOSE:
        return "the caller sent an item after it half-closed"
    return str(cancelled)


class SendFault(enum.Enum):
    STOPPED = enum.auto()
    ITEM_TOO_LARGE = enum.auto()
    """The item is over the op's `max_item_bytes`: the node would end the call `RESPONDER_FAILED`
    for it, so it is refused before it waits for credit or is written, and the handler may send a
    smaller one."""
    TOO_MANY_ITEMS = enum.auto()
    """The handler already sent the op's `max_items`."""


class ItemSendError(Exception):
    """Why an item was not sent."""

    def __init__(
        self,
        fault: SendFault,
        *,
        cancelled: Cancelled | None = None,
        size: int = 0,
        limit: int = 0,
    ) -> None:
        super().__init__(_send_text(fault, cancelled, size, limit))
        self.fault = fault
        self.cancelled = cancelled
        self.size = size
        self.limit = limit


def _send_text(fault: SendFault, cancelled: Cancelled | None, size: int, limit: int) -> str:
    if fault is SendFault.ITEM_TOO_LARGE:
        return f"an item of {size} bytes is over the {limit} the op allows"
    if fault is SendFault.TOO_MANY_ITEMS:
        return f"the op allows {limit} items and all were sent"
    return str(cancelled)


@dataclass(frozen=True)
class OutboundItem:
    seq: int
    payload: bytes


@dataclass(frozen=True)
class OutboundCredits:
    items: int
    bytes: int


Outbound = OutboundItem | OutboundCredits


@dataclass(frozen=True)
class _Done(Generic[T]):
    value: T


class Port:
    """What the handler of a streaming attempt and the Session share: the items each side owes the
    other and the credit that lets them go."""

    def __init__(
        self, start: StreamStart, first_item: bytes | None, stop: Stop, wake: Signal
    ) -> None:
        self._kind = start.kind
        self._credit = ItemCredit(start.credits, start.credit_bytes)
        self._next_seq = 1
        self._outbox: list[tuple[int, bytes]] = []
        self._pending_grant = (0, 0)
        self._incoming: list[bytes] = [] if first_item is None else [first_item]
        self._next_in = 1 if first_item is None else 2
        self._half_closed: int | None = None
        self._violation: IncomingError | None = None
        self._finished = False
        self._max_item_bytes = start.max_item_bytes
        self._max_items = start.max_items
        self._stop = stop
        self._wake = wake
        self._waiters: list[asyncio.Future[None]] = []

    @property
    def waiting(self) -> int:
        """How many reads and sends wait for something to change."""
        return len(self._waiters)

    def _changed(self) -> None:
        # A waiter leaves the list before anything but this call can end it, and this call empties
        # the list, so none that is listed is done.
        waiters, self._waiters = self._waiters, []
        for waiter in waiters:
            waiter.set_result(None)

    def _has_up(self) -> bool:
        return self._kind is not StreamKind.REQUEST_STREAM

    def _has_down(self) -> bool:
        return self._kind is not StreamKind.STREAM_REQUEST

    def item(self, seq: int, payload: bytes) -> None:
        """An item the caller sent on `up`."""
        if not self._has_up():
            _LOG.debug("an item came for a call that has no channel up")
            return
        if self._violation is not None or self._finished:
            return
        if self._half_closed is not None:
            self._violation = IncomingError(IncomingFault.ITEM_AFTER_HALF_CLOSE)
        elif seq == self._next_in:
            self._incoming.append(payload)
            self._next_in += 1
        else:
            self._violation = IncomingError(
                IncomingFault.OUT_OF_ORDER, expected=self._next_in, got=seq
            )
        self._changed()

    def credits(self, items: int, size: int) -> None:
        """What the caller added to the grant of `down`."""
        if not self._has_down():
            _LOG.debug("credits came for a call that has no channel down")
            return
        self._credit.add(items, size)
        self._changed()

    def half_close(self, seq: int) -> None:
        """The caller sent nothing more on `up`."""
        if not self._has_up():
            _LOG.debug("a half-close came for a call that has no channel up")
            return
        if self._violation is not None or self._finished:
            return
        if self._half_closed is not None:
            if self._half_closed == seq:
                return
            self._violation = IncomingError(IncomingFault.ITEM_AFTER_HALF_CLOSE)
        elif seq == self._next_in:
            self._half_closed = seq
        else:
            self._violation = IncomingError(
                IncomingFault.OUT_OF_ORDER, expected=self._next_in, got=seq
            )
        self._changed()

    def take_outbound(self, room: int) -> list[Outbound]:
        """At most `room` frames the Session owes the node, in the order they are due: the items,
        then the grant."""
        due: list[Outbound] = []
        while len(due) < room and self._outbox:
            seq, payload = self._outbox.pop(0)
            due.append(OutboundItem(seq, payload))
        if len(due) < room and self._pending_grant != (0, 0):
            items, size = self._pending_grant
            self._pending_grant = (0, 0)
            due.append(OutboundCredits(items, size))
        return due

    def has_outbound(self) -> bool:
        return bool(self._outbox) or self._pending_grant != (0, 0)

    async def _until(self, decide: Callable[[Cancelled | None], _Done[T] | None]) -> T:
        """Runs `decide` until it answers, waiting between tries for something to change: a frame
        of the node, a grant, or the stop. Nothing runs between a try and the wait, so a change is
        never missed."""
        while True:
            answer = decide(self._stop.reason)
            if answer is not None:
                return answer.value
            changed: asyncio.Future[None] = asyncio.get_running_loop().create_future()
            self._waiters.append(changed)
            stopped = asyncio.ensure_future(self._stop.wait())
            try:
                racing: set[asyncio.Future[Any]] = {changed, stopped}
                await asyncio.wait(racing, return_when=asyncio.FIRST_COMPLETED)
            finally:
                if changed in self._waiters:
                    self._waiters.remove(changed)
                changed.cancel()
                stopped.cancel()

    async def send(self, payload: bytes) -> None:
        length = len(payload)

        def decide(stop: Cancelled | None) -> _Done[ItemSendError | None] | None:
            if stop is not None:
                return _Done(ItemSendError(SendFault.STOPPED, cancelled=stop))
            if length > self._max_item_bytes:
                return _Done(
                    ItemSendError(SendFault.ITEM_TOO_LARGE, size=length, limit=self._max_item_bytes)
                )
            if self._max_items is not None and self._next_seq > self._max_items:
                return _Done(ItemSendError(SendFault.TOO_MANY_ITEMS, limit=self._max_items))
            if not self._credit.try_take(length):
                return None
            self._outbox.append((self._next_seq, payload))
            self._next_seq += 1
            return _Done(None)

        refused = await self._until(decide)
        if refused is not None:
            raise refused
        self._wake.notify()

    async def next(self) -> bytes | None:
        """The next item, none once the caller half-closed and every item was read; the error that
        ends the items is raised once."""

        def decide(stop: Cancelled | None) -> _Done[bytes | IncomingError | None] | None:
            if self._finished:
                return _Done(None)
            if stop is not None:
                self._finished = True
                self._incoming.clear()
                return _Done(IncomingError(IncomingFault.STOPPED, cancelled=stop))
            if self._incoming:
                taken = self._incoming.pop(0)
                items, size = self._pending_grant
                self._pending_grant = (items + 1, size + len(taken))
                return _Done(taken)
            if self._violation is not None:
                self._finished = True
                return _Done(self._violation)
            if self._half_closed is not None:
                self._finished = True
                return _Done(None)
            return None

        read = await self._until(decide)
        if isinstance(read, IncomingError):
            raise read
        if read is not None:
            self._wake.notify()
        return read


class RawIncoming:
    """The caller's items of a streaming call, as bytes."""

    def __init__(self, port: Port) -> None:
        self._port = port

    async def next(self) -> bytes | None:
        """The next item, none once the caller half-closed and every item was read, or the error
        that ends them."""
        return await self._port.next()


class Incoming(Generic[T]):
    """The caller's items of a streaming call. Taking an item grants the caller credit for one
    more."""

    def __init__(self, raw: RawIncoming, decode: Callable[[bytes], T]) -> None:
        self._raw = raw
        self._decode = decode

    async def next(self) -> T | None:
        """The next item, none once the caller half-closed and every item was read, or the error
        that ends them. An item that does not decode is an error in its place: the items after it
        are read."""
        read = await self._raw.next()
        if read is None:
            return None
        try:
            return self._decode(read)
        except DecodeError as error:
            raise IncomingError(IncomingFault.UNDECODABLE, description=str(error)) from error

    def __aiter__(self) -> Incoming[T]:
        return self

    async def __anext__(self) -> T:
        read = await self.next()
        if read is None:
            raise StopAsyncIteration
        return read


class RawSender:
    """Where a handler writes the items of its call, as bytes."""

    def __init__(self, port: Port) -> None:
        self._port = port

    async def send(self, payload: bytes) -> None:
        """Writes one item once the grant covers it, waiting for credit while it does not."""
        await self._port.send(payload)


class Sender(Generic[T]):
    """Where a handler writes the items of its call. `send` waits for the credit the caller
    grants."""

    def __init__(self, raw: RawSender, encode: Callable[[T], bytes]) -> None:
        self._raw = raw
        self._encode = encode

    async def send(self, item: T) -> None:
        """Writes one item once the grant covers it, waiting for credit while it does not."""
        await self._raw.send(self._encode(item))
