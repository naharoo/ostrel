"""The attributes the node resolved for an identity, read by name."""

from __future__ import annotations

import enum
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Iterator, Mapping

    from ostrel.gateway.v1 import gateway_pb2 as pb


class _Kind(enum.Enum):
    BOOL = "bool"
    INT = "int"
    STRING = "string"
    STRING_LIST = "string_list"


class AttributeValue:
    """One value of an attribute, in the type the node resolved it to."""

    __slots__ = ("_kind", "_value")

    def __init__(self, kind: _Kind, value: object) -> None:
        self._kind = kind
        self._value = value

    @classmethod
    def boolean(cls, value: bool) -> AttributeValue:  # noqa: FBT001
        return cls(_Kind.BOOL, value)

    @classmethod
    def integer(cls, value: int) -> AttributeValue:
        """A 64-bit integer, exact whatever its size."""
        return cls(_Kind.INT, value)

    @classmethod
    def string(cls, value: str) -> AttributeValue:
        return cls(_Kind.STRING, value)

    @classmethod
    def string_list(cls, values: list[str] | tuple[str, ...]) -> AttributeValue:
        return cls(_Kind.STRING_LIST, tuple(values))

    def as_bool(self) -> bool | None:
        return self._value if self._kind is _Kind.BOOL else None  # type: ignore[return-value]

    def as_int(self) -> int | None:
        return self._value if self._kind is _Kind.INT else None  # type: ignore[return-value]

    def as_str(self) -> str | None:
        return self._value if self._kind is _Kind.STRING else None  # type: ignore[return-value]

    def as_string_list(self) -> tuple[str, ...] | None:
        return self._value if self._kind is _Kind.STRING_LIST else None  # type: ignore[return-value]

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, AttributeValue):
            return NotImplemented
        return (self._kind, self._value) == (other._kind, other._value)

    def __hash__(self) -> int:
        return hash((self._kind, self._value))

    def __repr__(self) -> str:
        return f"AttributeValue({self._kind.value}={self._value!r})"


def _value_of(wire: pb.AttributeValue) -> AttributeValue | None:
    kind = wire.WhichOneof("kind")
    if kind == "string_value":
        return AttributeValue.string(wire.string_value)
    if kind == "bool_value":
        return AttributeValue.boolean(wire.bool_value)
    if kind == "int_value":
        return AttributeValue.integer(wire.int_value)
    if kind == "string_list_value":
        return AttributeValue.string_list(list(wire.string_list_value.values))
    return None


class Attributes:
    """The attributes of an identity: a map from a name to a value."""

    def __init__(self, fields: Mapping[str, AttributeValue]) -> None:
        self._fields = dict(sorted(fields.items()))

    @classmethod
    def of(cls, wire: Mapping[str, pb.AttributeValue]) -> Attributes:
        """The attributes of a message from the node. A value without a kind, which a node of this
        version does not send, is left out."""
        read = ((name, _value_of(value)) for name, value in wire.items())
        return cls({name: value for name, value in read if value is not None})

    def get(self, name: str) -> AttributeValue | None:
        return self._fields.get(name)

    def __len__(self) -> int:
        return len(self._fields)

    def __iter__(self) -> Iterator[tuple[str, AttributeValue]]:
        return iter(self._fields.items())

    def __repr__(self) -> str:
        return f"Attributes({self._fields!r})"
