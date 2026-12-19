"""The handlers a responder serves: one function per op of one contract, and the contract they
belong to.

A generated stub builds `Handlers` from the handler class a service's author implemented; nothing
in here is meant to be written by hand.
"""

from __future__ import annotations

import enum
from collections.abc import Awaitable, Callable
from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel.call import is_op_id
from ostrel.responder.handled import Handled
from ostrel.responder.pattern import StreamKind

if TYPE_CHECKING:
    from collections.abc import Iterable, Iterator

Run = Callable[..., Awaitable[Handled]]
"""What serves an op: a unary one is called with the context and the request bytes, a streaming
one with the context, the request bytes, the incoming and the sender."""

_ALGORITHM_PREFIX = "sha256:"
_DIGEST_LENGTH = 64
_HEX = frozenset("0123456789abcdef")


class HandlersFault(enum.Enum):
    OP_UNREADABLE = enum.auto()
    CONTENT_HASH_UNREADABLE = enum.auto()
    NO_HANDLERS = enum.auto()
    OP_HANDLED_TWICE = enum.auto()
    DIFFERENT_CONTRACTS = enum.auto()


class HandlersError(ValueError):
    """Handlers that cannot serve a contract."""

    def __init__(self, fault: HandlersFault, message: str) -> None:
        super().__init__(message)
        self.fault = fault


def op_key(op: str) -> tuple[str, str, str]:
    """The order of op ids: package, then service, then method."""
    qualified, _, method = op.partition("/")
    package, _, service = qualified.rpartition(".")
    return package, service, method


def contract_of(op: str) -> str:
    """The package of the contract an op belongs to."""
    return op_key(op)[0]


def _hash_fault(text: str) -> str | None:
    if not text.startswith(_ALGORITHM_PREFIX):
        return f"content hash must start with `{_ALGORITHM_PREFIX}`"
    digest = text[len(_ALGORITHM_PREFIX) :]
    for position, character in enumerate(digest):
        if character not in _HEX:
            return (
                "content hash digest may contain only lowercase hex digits, "
                f"found {character!r} at character {position}"
            )
    if len(digest) != _DIGEST_LENGTH:
        return f"content hash digest is {len(digest)} characters long, expected {_DIGEST_LENGTH}"
    return None


@dataclass(frozen=True)
class Handler:
    """The function that serves one op."""

    op: str
    stream_kind: StreamKind | None
    """The exchange pattern this handler serves when its op is a stream, none for a unary op."""
    run: Run

    @staticmethod
    def _named(op: str) -> str:
        if not is_op_id(op):
            raise HandlersError(HandlersFault.OP_UNREADABLE, f"`{op}` is no op id")
        return op

    @classmethod
    def unary(cls, op: str, run: Run) -> Handler:
        return cls(cls._named(op), None, run)

    @classmethod
    def request_stream(cls, op: str, run: Run) -> Handler:
        return cls(cls._named(op), StreamKind.REQUEST_STREAM, run)

    @classmethod
    def stream_request(cls, op: str, run: Run) -> Handler:
        return cls(cls._named(op), StreamKind.STREAM_REQUEST, run)

    @classmethod
    def channel(cls, op: str, run: Run) -> Handler:
        return cls(cls._named(op), StreamKind.CHANNEL, run)


class Handlers:
    """The handlers of the ops of one contract, with the contract they were generated from, which a
    registration names the ops of."""

    def __init__(
        self, *, content_hash: str, descriptor_set: bytes, entries: Iterable[Handler]
    ) -> None:
        fault = _hash_fault(content_hash)
        if fault is not None:
            raise HandlersError(
                HandlersFault.CONTENT_HASH_UNREADABLE,
                f"the content hash of the contract is unreadable: {fault}",
            )
        self.content_hash = content_hash
        self.descriptor_set = descriptor_set
        self._by_op: dict[str, Handler] = {}
        for entry in entries:
            self._add(entry)
        if not self._by_op:
            raise HandlersError(HandlersFault.NO_HANDLERS, "no handler is given to serve")

    def _add(self, handler: Handler) -> None:
        if handler.op in self._by_op:
            raise HandlersError(
                HandlersFault.OP_HANDLED_TWICE, f"the op `{handler.op}` has two handlers"
            )
        self._by_op[handler.op] = handler

    def and_(self, other: Handlers) -> Handlers:
        """The handlers of two services of one contract, served together."""
        if self.content_hash != other.content_hash:
            raise HandlersError(
                HandlersFault.DIFFERENT_CONTRACTS,
                "the handlers belong to two contracts, "
                f"`{self.content_hash}` and `{other.content_hash}`",
            )
        return Handlers(
            content_hash=self.content_hash,
            descriptor_set=self.descriptor_set,
            entries=[*self._by_op.values(), *other._by_op.values()],
        )

    def ops(self) -> Iterator[str]:
        """The ops that have a handler, in op id order."""
        return iter(sorted(self._by_op, key=op_key))

    def handler(self, op: str) -> Handler | None:
        return self._by_op.get(op)
